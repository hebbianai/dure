// `dure turn` (#4860): heavy builds and tests of several agents take turns on
// one computer. Holds an open persistent connection to this computer's local
// backend until the process exits, so the turn ends automatically on exit,
// crash or kill. Without a running backend, runs at once with one stderr line.

import { lstatSync } from "node:fs";
import { createConnection } from "node:net";
import { constants as osConstants } from "node:os";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { requestPastAdmission } from "./backend-admission.mjs";
import { gatewayArguments, ownerOnlySocket } from "./backend-local-reply.mjs";
import { localEndpointSupported } from "./backend-profiles.mjs";
import { recordedLocalBackend } from "./backend-query-context.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import {
  createBackendTransportRequest,
  MAX_BACKEND_TRANSPORT_RESPONSE_BYTES,
  parseBackendTransportResponse,
  performBackendProfileRequest,
} from "./backend-transport.mjs";
import { missingOptionValue } from "./option-value.mjs";
import { agentDisplayName, agentsInSession } from "./client-registry.mjs";
import { callerClaim, nobodyAtTerminal } from "./contracts/caller-agent-environment.mjs";
import { controlPlaneProgram, spawn } from "./program-launch.mjs";
import { commandLine } from "./secret-run-command.mjs";

export const HEAVY_TURN_CAPABILITY = "heavy_turn.v1";
const PERSISTENT_CAPABILITY = "backend.connection.persistent";
const TURN_ID_ENV = "DURE_TURN_ID";
const UNMANAGED_TURN_ID = "unmanaged";
const HANDSHAKE_TIMEOUT_MS = 5_000;
const REQUEST_DEADLINE_MS = 10_000;
const RECONNECT_PAUSES_MS = [250, 500, 1_000, 1_500, 2_000];
const MAX_IMMEDIATE_SWITCH_HOPS = 2;
const MAX_LIMIT = 64;
const GIB = 1024 * 1024 * 1024;
const NO_BACKEND_LINE = "Dure isn't running, so this runs now.";
const OLDER_BACKEND_LINE = "This Dure backend is older than dure turn, so this runs now.";
const UNIT_FORMATS = new Map();

function formatUnit(value, unit) {
  let formatter = UNIT_FORMATS.get(unit);
  if (!formatter) {
    formatter = new Intl.NumberFormat("en", { style: "unit", unit, unitDisplay: "short", useGrouping: false });
    UNIT_FORMATS.set(unit, formatter);
  }
  return formatter.format(value);
}

export const TURN_HELP = `dure turn — take turns running heavy builds and tests on this computer

  dure turn [--] <command> [arguments...]
  dure turn --list [--backend ID] [--json]
  dure turn --limit <N|auto> [--backend ID] [--json]

Runs <command> when it is its turn, passing stdin, stdout, stderr, exit code
and Ctrl+C through as if it ran alone, without a shell. Prints one line on
stderr when it waits, and nothing extra when it starts at once. A turn ends
with its process (also after a crash or kill), nested turns do not wait for
themselves, and without a backend the command runs at once with one line on
stderr. --limit N (1-${MAX_LIMIT}) overrides the hardware default; --limit auto restores it.`;

const usage = (message) => new Error(`${message}\n\n${TURN_HELP}`);
const signalExitCode = (signal) => 128 + (osConstants.signals[signal] ?? 0);

function listenSignals(signals, platform, handler) {
  const names = platform === "win32" ? ["SIGINT", "SIGTERM"] : ["SIGINT", "SIGTERM", "SIGHUP"];
  for (const name of names) signals.on(name, handler);
  return () => { for (const name of names) signals.off(name, handler); };
}

function parseLimitValue(raw) {
  if (!raw) {
    const message = `--limit needs a number (1-${MAX_LIMIT}) or auto.`;
    throw raw === undefined ? new Error(message) : usage(message);
  }
  if (raw.toLowerCase() === "auto") return null;
  if (!/^[1-9][0-9]*$/u.test(raw) || Number(raw) > MAX_LIMIT) {
    throw usage(`--limit must be between 1 and ${MAX_LIMIT}, or auto.`);
  }
  return Number(raw);
}

/** Parses `dure turn ...` arguments without touching options belonging to the wrapped command. */
export function parseTurnCommand(args) {
  let list = false, hasLimit = false, limit = null, json = false, backend, command = [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--") { command = args.slice(i + 1); break; }
    if (arg === "--help" || arg === "-h" || (i === 0 && arg === "help")) return { action: "help" };
    if (arg === "--list") { list = true; continue; }
    if (arg === "--json") { json = true; continue; }
    if (arg === "--limit" || arg.startsWith("--limit=")) {
      if (hasLimit) throw usage("--limit was given twice.");
      limit = parseLimitValue(arg === "--limit" ? args[++i] : arg.slice(8));
      hasLimit = true;
      continue;
    }
    if (arg === "--backend" || arg.startsWith("--backend=")) {
      if (backend !== undefined) throw usage("--backend was given twice.");
      backend = arg === "--backend" ? args[++i] : arg.slice(10);
      if (backend === undefined) throw new Error(missingOptionValue(arg));
      if (!backend || backend.startsWith("--")) throw usage("--backend needs a value.");
      continue;
    }
    if (arg.startsWith("--") || (arg.startsWith("-") && arg.length > 1)) {
      throw usage(`Unknown option ${arg}. Put the command after -- if it starts with a dash.`);
    }
    command = args.slice(i);
    break;
  }
  if (list && hasLimit) throw usage("Use either --list or --limit, not both.");
  if (list) {
    if (command.length > 0) throw usage("--list does not take a command.");
    return { action: "list", json, backend };
  }
  if (hasLimit) {
    if (command.length > 0) throw usage("--limit does not take a command.");
    return { action: "configure", limit, json, backend };
  }
  if (json || backend !== undefined) throw usage("--json and --backend apply only to --list and --limit.");
  if (command.length === 0) throw usage("Name the command to run, e.g. dure turn -- pnpm test.");
  return { action: "run", command };
}

/** Elapsed duration in the app's short unit form (`compactDuration`), e.g. "45 sec", "2 min", "1 hr 5 min". */
export function formatTurnDuration(ms) {
  const seconds = Math.floor(Math.max(0, ms) / 1000);
  if (seconds < 60) return formatUnit(seconds, "second");
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return formatUnit(minutes, "minute");
  const hours = Math.floor(minutes / 60), rem = minutes % 60;
  return rem === 0 ? formatUnit(hours, "hour") : `${formatUnit(hours, "hour")} ${formatUnit(rem, "minute")}`;
}

function oneLine(text, maxChars) {
  const cleaned = String(text ?? "").replace(/[\u0000-\u001f\u007f]+/gu, " ").trim();
  return cleaned.length <= maxChars ? cleaned : `${cleaned.slice(0, maxChars - 1).trimEnd()}…`;
}

/** Formats the single stderr line printed when a command waits for its turn. */
export function formatWaitLine(waiting, nowMs = Date.now()) {
  const running = Array.isArray(waiting?.running) ? waiting.running : [];
  const queuedAhead = Math.max(0, (Number(waiting?.position) || 1) - 1);
  const ahead = Math.max(1, Number(waiting?.ahead) || (running.length + queuedAhead));
  const started = running.map((item) => item?.startedAtMs).filter(Number.isFinite);
  const elapsed = formatTurnDuration(started.length ? Math.max(0, nowMs - Math.min(...started)) : 0);
  const shown = running.slice(0, 2).map((item) => {
    const cmd = oneLine(item?.command, 72), holder = item?.holder ? oneLine(item.holder, 32) : "";
    return holder && cmd ? `${holder}: ${cmd}` : (holder || cmd);
  }).filter(Boolean);
  if (running.length > shown.length) shown.push(`${running.length - shown.length} more running`);
  if (queuedAhead > 0) shown.push(`${queuedAhead} waiting ahead`);
  const head = `Waits for ${ahead} ${ahead === 1 ? "other heavy command" : "other heavy commands"} (${elapsed})`;
  return shown.length ? `${head} — ${shown.join(", ")}` : head;
}

function formatHardware(hw) {
  const parts = [];
  if (Number.isInteger(hw?.logicalCores) && hw.logicalCores > 0) {
    parts.push(`${hw.logicalCores} ${hw.logicalCores === 1 ? "core" : "cores"}`);
  }
  const gib = Number.isFinite(hw?.physicalMemoryBytes) ? Math.round(hw.physicalMemoryBytes / GIB) : 0;
  if (gib > 0) parts.push(`${gib} GiB memory`);
  return parts.join(", ");
}

/** Formats `dure turn --list` for human output. */
export function formatTurnList(result, nowMs = Date.now()) {
  const hw = formatHardware(result.hardware);
  const busyNote = result.configuredLimit == null && result.hostBusy && result.limit < result.defaultLimit
    ? `, computer is busy (capped at ${result.limit})`
    : "";
  const header = result.configuredLimit != null
    ? `Heavy commands at once: ${result.limit} (Auto is ${result.defaultLimit}${hw ? ` — ${hw}` : ""})`
    : `Heavy commands at once: Auto (${result.defaultLimit}${hw ? ` — ${hw}` : ""})${busyNote}`;
  const running = Array.isArray(result.running) ? result.running : [];
  const waiting = Array.isArray(result.waiting) ? result.waiting : [];
  if (running.length === 0 && waiting.length === 0) return `${header}\nNo heavy commands running or waiting.`;
  const row = (item, timeMs, prefix = "  ") =>
    `${prefix}${item.holder ? oneLine(item.holder, 32) : "(unregistered)"}  ${oneLine(item.command, 120)}  ${formatTurnDuration(nowMs - (timeMs ?? nowMs))}`;
  const lines = [header];
  if (running.length) lines.push("", `Running (${running.length}/${result.limit}):`, ...running.map((i) => row(i, i.startedAtMs)));
  if (waiting.length) lines.push("", `Waiting (${waiting.length}):`, ...waiting.map((i) => row(i, i.enqueuedAtMs, `  ${i.position}. `)));
  return lines.join("\n");
}

function localHolderHint(loadRegistry, caller, environment) {
  if (!caller || typeof loadRegistry !== "function") return undefined;
  try {
    const registry = loadRegistry();
    const matches = caller.agentId
      ? (Array.isArray(registry?.agents) ? registry.agents.filter((a) => a?.id === caller.agentId) : [])
      : (environment?.HMUX_SESSION_ID ? agentsInSession(registry, environment.HMUX_SESSION_ID) : []);
    return matches.length === 1 ? agentDisplayName(matches[0]) || undefined : undefined;
  } catch {
    return undefined;
  }
}

/** Runs `command` directly (no shell) with inherited stdio and Ctrl+C forwarding. */
export function runTurnChild(
  command,
  {
    cwd = process.cwd(), environment = process.env, platform = process.platform,
    streams = [process.stdin, process.stdout, process.stderr], spawnProcess = spawn,
    stderr = (text) => process.stderr.write(text), signals = process,
  } = {},
) {
  const unstarted = (error) => {
    stderr(`dure turn: could not start ${command[0]} (${error?.code ?? "error"}).\n`);
    return error?.code === "EACCES" ? 126 : 127;
  };
  return new Promise((resolve) => {
    let child;
    try { child = spawnProcess(command[0], command.slice(1), { cwd, env: environment, stdio: "inherit" }); }
    catch (error) { return resolve(unstarted(error)); }
    let settled = false;
    const detach = listenSignals(signals, platform, (sig) => {
      if (sig === "SIGINT" && (platform === "win32" || !nobodyAtTerminal(streams))) return;
      if (child.exitCode === null && child.signalCode === null) { try { child.kill(sig); } catch {} }
    });
    const finish = (exitCode) => { if (settled) return; settled = true; detach(); resolve(exitCode); };
    child.once("error", (error) => finish(unstarted(error)));
    child.once("close", (code, signal) => finish(code ?? (signal ? signalExitCode(signal) : 1)));
  });
}

function openLocalTurnStream(profile, input, { connect = createConnection, lstat = lstatSync, platform = process.platform, environment = process.env, spawnProcess = spawn } = {}) {
  const endpoint = profile?.transport?.endpoint;
  if (!localEndpointSupported(endpoint, platform)) return null;
  const frames = [], waiters = [];
  let buffer = Buffer.alloc(0), closed = false, closeReason = "closed", closeTransport = () => {};
  const settle = () => {
    while (waiters.length && (frames.length || closed)) {
      waiters.shift().resolve(frames.length ? { ok: true, line: frames.shift() } : { ok: false, reason: closeReason });
    }
  };
  const end = (reason, flush = false) => {
    if (flush && buffer.length) { frames.push(buffer); buffer = Buffer.alloc(0); }
    if (closed) return;
    closed = true; closeReason = reason; closeTransport(); settle();
  };
  const onChunk = (chunk) => {
    if (closed) return;
    const part = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    if (buffer.length + part.length > MAX_BACKEND_TRANSPORT_RESPONSE_BYTES) return end("output_limit");
    buffer = buffer.length ? Buffer.concat([buffer, part]) : part;
    for (let nl; (nl = buffer.indexOf(0x0a)) !== -1;) {
      frames.push(buffer.subarray(0, nl));
      buffer = buffer.subarray(nl + 1);
    }
    settle();
  };
  if (platform === "win32") {
    const program = controlPlaneProgram(environment, platform);
    if (!program) return null;
    let gateway;
    try {
      gateway = spawnProcess(program, gatewayArguments(endpoint.name, profile.expected.generation),
        { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: environment });
    } catch { return null; }
    closeTransport = () => {
      try { gateway.stdin?.end(); } catch {}
      if (gateway.exitCode === null && gateway.signalCode === null) { try { gateway.kill("SIGTERM"); } catch {} }
    };
    gateway.stdout.on("data", onChunk);
    gateway.stderr.resume();
    gateway.stdin.on("error", () => end("unavailable"));
    gateway.once("error", () => end("unavailable"));
    gateway.once("close", () => end("closed", true));
    gateway.stdin.write(input);
  } else {
    let socket;
    try { socket = connect(endpoint.path); } catch { return null; }
    closeTransport = () => { try { socket.destroy(); } catch {} };
    socket.on("connect", () => {
      if (!ownerOnlySocket(endpoint.path, lstat)) return end("peer_untrusted");
      if (!closed) socket.write(input);
    });
    socket.on("data", onChunk);
    socket.once("end", () => end("closed", true));
    socket.once("close", () => end("closed"));
    socket.once("error", () => end("unavailable"));
  }
  return {
    nextFrame({ timeoutMs, signal } = {}) {
      if (frames.length) return Promise.resolve({ ok: true, line: frames.shift() });
      if (closed) return Promise.resolve({ ok: false, reason: closeReason });
      if (signal?.aborted) return Promise.resolve({ ok: false, reason: "aborted" });
      return new Promise((resolve) => {
        let timer;
        const drop = (reason) => {
          const idx = waiters.indexOf(entry);
          if (idx >= 0) waiters.splice(idx, 1);
          entry.resolve({ ok: false, reason });
        };
        const onAbort = () => drop("aborted");
        const entry = { resolve(v) { clearTimeout(timer); signal?.removeEventListener("abort", onAbort); resolve(v); } };
        if (timeoutMs !== undefined) timer = setTimeout(() => drop("timeout"), timeoutMs);
        signal?.addEventListener("abort", onAbort, { once: true });
        waiters.push(entry);
      });
    },
    close: () => end("client_closed"),
  };
}

function sameLocalProfile(left, right) {
  return Boolean(left && right) &&
    left.expected?.generation === right.expected?.generation &&
    left.transport?.endpoint?.kind === right.transport?.endpoint?.kind &&
    left.transport?.endpoint?.path === right.transport?.endpoint?.path &&
    left.transport?.endpoint?.name === right.transport?.endpoint?.name;
}

function isUnsupportedTurnError(error) {
  return ["backend_transport_capability_missing", "backend_transport_profile_capability_missing"].includes(error?.code)
    || error?.details?.code === "backend_operation_unsupported";
}

function isSwitchOrBusyError(error) {
  if (["backend_transport_unavailable", "backend_transport_generation_mismatch", "backend_transport_timeout"].includes(error?.code)) {
    return true;
  }
  const remote = error?.details?.code;
  return remote === "recovering" || remote === "backend_busy" ||
    remote === "backend_request_deadline_exceeded" || remote === "backend_subscription_capacity";
}

async function acquireTurn(loadBackend, {
  command, cwd, environment, loadRegistry, platform, stderr, now, signals, openStream, pause,
  reconnectPauses = RECONNECT_PAUSES_MS,
}) {
  const existing = environment[TURN_ID_ENV];
  const unmanagedNested = existing === UNMANAGED_TURN_ID;
  const fallback = (notice) => ({
    mode: "fallback",
    turnId: existing || UNMANAGED_TURN_ID,
    fallbackNotice: unmanagedNested ? null : notice,
  });
  if (unmanagedNested) return fallback(NO_BACKEND_LINE);
  const readBackend = () => Promise.resolve(loadBackend()).catch(() => null);
  let backend = await readBackend();
  if (!backend?.profile) return fallback(NO_BACKEND_LINE);

  const caller = callerClaim(environment);
  const holder = localHolderHint(loadRegistry, caller, environment);
  const displayCommand = commandLine(command).slice(0, 256);
  const makeRequest = (profile) => createBackendTransportRequest(profile, {
    operation: "heavy_turn.acquire",
    body: {
      schemaVersion: 1, command: displayCommand, cwd,
      ...(caller ? { caller } : {}), ...(holder ? { holder } : {}),
      ...(existing ? { parentTurnId: existing } : {}),
    },
    requiredCapabilities: [PERSISTENT_CAPABILITY, HEAVY_TURN_CAPABILITY],
    connection: { mode: "persistent_v1" },
  });

  const abort = new AbortController();
  let interruptedBy = null;
  let activeStream = null;
  const detach = listenSignals(signals, platform, (sig) => {
    interruptedBy ??= sig;
    abort.abort();
    activeStream?.close();
  });
  const abortablePause = (ms) => {
    if (abort.signal.aborted) return Promise.resolve();
    if (typeof pause === "function") {
      return new Promise((resolve, reject) => {
        const onAbort = () => resolve();
        abort.signal.addEventListener("abort", onAbort, { once: true });
        Promise.resolve(pause(ms)).then(
          () => { abort.signal.removeEventListener("abort", onAbort); resolve(); },
          (err) => { abort.signal.removeEventListener("abort", onAbort); reject(err); },
        );
      });
    }
    return new Promise((resolve) => {
      const onAbort = () => { clearTimeout(timer); resolve(); };
      const timer = setTimeout(() => {
        abort.signal.removeEventListener("abort", onAbort);
        resolve();
      }, ms);
      abort.signal.addEventListener("abort", onAbort, { once: true });
    });
  };
  let waitLinePrinted = false;
  let retryIndex = 0;
  let immediateHops = 0;
  const waitForReplacement = async (previousProfile) => {
    const refreshed = await readBackend();
    if (refreshed?.profile && !sameLocalProfile(previousProfile, refreshed.profile) && immediateHops < MAX_IMMEDIATE_SWITCH_HOPS) {
      immediateHops += 1;
      backend = refreshed;
      return true;
    }
    if (retryIndex >= reconnectPauses.length) return false;
    await abortablePause(reconnectPauses[retryIndex]);
    retryIndex += 1;
    if (interruptedBy) return false;
    backend = await readBackend();
    return true;
  };
  try {
    for (;;) {
      if (interruptedBy) return { mode: "interrupted", signal: interruptedBy };
      if (!backend?.profile) {
        if (!await waitForReplacement(null)) {
          return interruptedBy ? { mode: "interrupted", signal: interruptedBy } : fallback(NO_BACKEND_LINE);
        }
        continue;
      }
      const caps = backend.profile.expected?.capabilities ?? [];
      if (!caps.includes(HEAVY_TURN_CAPABILITY) || !caps.includes(PERSISTENT_CAPABILITY)) {
        return fallback(OLDER_BACKEND_LINE);
      }

      let built;
      try {
        built = makeRequest(backend.profile);
      } catch (error) {
        return fallback(isUnsupportedTurnError(error) ? OLDER_BACKEND_LINE : NO_BACKEND_LINE);
      }
      const stream = openStream(backend.profile, built.bytes, { platform, environment });
      let retryableFailure = !stream;
      let parsed = null;
      if (stream) {
        activeStream = stream;
        const first = await stream.nextFrame({ timeoutMs: HANDSHAKE_TIMEOUT_MS, signal: abort.signal });
        if (interruptedBy) { stream.close(); return { mode: "interrupted", signal: interruptedBy }; }
        if (!first.ok) {
          stream.close();
          retryableFailure = true;
        } else {
          try {
            parsed = parseBackendTransportResponse(first.line, {
              nowMs: now(), profile: backend.profile, requestId: built.request.requestId, requiredCapabilities: built.requiredCapabilities,
            });
          } catch (error) {
            stream.close();
            if (interruptedBy) return { mode: "interrupted", signal: interruptedBy };
            if (isUnsupportedTurnError(error)) return fallback(OLDER_BACKEND_LINE);
            if (isSwitchOrBusyError(error)) retryableFailure = true;
            else return fallback(NO_BACKEND_LINE);
          }
        }
      }

      if (retryableFailure) {
        if (!await waitForReplacement(backend.profile)) {
          return interruptedBy ? { mode: "interrupted", signal: interruptedBy } : fallback(NO_BACKEND_LINE);
        }
        continue;
      }

      retryIndex = 0;
      immediateHops = 0;
      const { result } = parsed;
      if (result?.state === "inherited") { stream.close(); return { mode: "inherited", turnId: result.turnId }; }
      if (result?.state === "granted") return { mode: "held", turnId: result.turnId, release: () => stream.close() };
      if (result?.state !== "waiting") { stream.close(); return fallback(NO_BACKEND_LINE); }

      if (!waitLinePrinted) {
        stderr(`${formatWaitLine(result, now())}\n`);
        waitLinePrinted = true;
      }
      for (;;) {
        const next = await stream.nextFrame({ signal: abort.signal });
        if (interruptedBy) { stream.close(); return { mode: "interrupted", signal: interruptedBy }; }
        if (!next.ok) {
          // Wait connection closed (for example during a backend update): re-read
          // the local backend and get in line on the replacement rather than
          // releasing every waiting command at once.
          stream.close();
          if (!await waitForReplacement(backend.profile)) {
            return interruptedBy ? { mode: "interrupted", signal: interruptedBy } : fallback(NO_BACKEND_LINE);
          }
          break;
        }
        let frame;
        try { frame = JSON.parse(next.line.toString("utf8")); } catch { continue; }
        if (frame?.kind === "dure.backend.event" && frame.event?.topic === "heavy_turn.granted" &&
            frame.event?.subscriptionRequestId === built.request.requestId && frame.event?.turnId === result.turnId) {
          return { mode: "held", turnId: result.turnId, release: () => stream.close() };
        }
      }
    }
  } finally {
    detach();
  }
}

/** Runs `dure turn`, `dure turn --list`, or `dure turn --limit`, returning exit status. */
export async function runTurnCommand(
  args,
  {
    cwd = process.cwd(), environment = process.env, platform = process.platform,
    loadBackend = recordedLocalBackend, resolveBackend, loadRegistry,
    requestBackend = performBackendProfileRequest, openStream = openLocalTurnStream, runChild = runTurnChild,
    stdout = (text) => process.stdout.write(text), stderr = (text) => process.stderr.write(text),
    now = Date.now, signals = process, pause,
  } = {},
) {
  const parsed = parseTurnCommand(args);
  if (parsed.action === "help") { stdout(`${TURN_HELP}\n`); return 0; }

  if (parsed.action === "run") {
    const turn = await acquireTurn(loadBackend, {
      command: parsed.command, cwd, environment, loadRegistry, platform, stderr, now, signals, openStream, pause,
    });
    if (turn.mode === "interrupted") return signalExitCode(turn.signal);
    if (turn.fallbackNotice) stderr(`${turn.fallbackNotice}\n`);
    const childEnv = turn.turnId ? { ...environment, [TURN_ID_ENV]: turn.turnId } : environment;
    try { return await runChild(parsed.command, { cwd, environment: childEnv, platform, stderr, signals }); }
    finally { turn.release?.(); }
  }

  const writeError = (error, profile) => {
    const failure = isBackendRequestError(error)
      ? backendRequestFailure(error, profile)
      : { code: "backend_transport_unavailable", message: error instanceof Error ? error.message : String(error) };
    if (parsed.json) {
      stdout(`${JSON.stringify({ schemaVersion: 1, kind: "dure.turn.error", error: failure }, null, 2)}\n`);
    } else {
      stderr(`${failure.message ?? failure.code}\n`);
    }
    return 2;
  };
  const writeNoBackendList = () => {
    stdout(parsed.json
      ? `${JSON.stringify({ schemaVersion: 1, kind: "dure.turn.list", backendRunning: false, limit: null, running: [], waiting: [] }, null, 2)}\n`
      : "No local Dure backend is running; no heavy commands are tracked.\n");
    return 0;
  };

  const takesChanges = parsed.action === "configure";
  const backend = (parsed.backend !== undefined || takesChanges) && typeof resolveBackend === "function"
    ? await resolveBackend(
      { backendSpecified: true, backend: parsed.backend ?? APP_BACKEND_ID },
      { takesChanges },
    )
    : await loadBackend().catch(() => null);

  if (!backend || backend.error) {
    if (parsed.action === "list" && parsed.backend === undefined && !backend?.error) return writeNoBackendList();
    return writeError(backend?.error ?? new Error("No local Dure backend is running."), null);
  }

  const operation = parsed.action === "list" ? "heavy_turn.list" : "heavy_turn.configure";
  const body = parsed.action === "list" ? { schemaVersion: 1 } : { schemaVersion: 1, limit: parsed.limit };
  try {
    const { result } = await requestPastAdmission(
      () => requestBackend(backend.profile, { operation, body, requiredCapabilities: [HEAVY_TURN_CAPABILITY] },
        { ...backend.transportOptions, deadlineMs: REQUEST_DEADLINE_MS }),
      { pause },
    );
    if (parsed.action === "list") {
      stdout(parsed.json
        ? `${JSON.stringify({ schemaVersion: 1, kind: "dure.turn.list", backendRunning: true, ...result }, null, 2)}\n`
        : `${formatTurnList(result, now())}\n`);
    } else if (parsed.json) {
      stdout(`${JSON.stringify({ schemaVersion: 1, kind: "dure.turn.configure", ...result }, null, 2)}\n`);
    } else {
      const hw = formatHardware(result.hardware);
      stdout(result.configuredLimit === null
        ? `Heavy commands at once set to Auto (${result.defaultLimit}${hw ? ` — ${hw}` : ""}).\n`
        : `Heavy commands at once set to ${result.limit} (Auto is ${result.defaultLimit}${hw ? ` — ${hw}` : ""}).\n`);
    }
    return 0;
  } catch (error) {
    if (parsed.action === "list" && parsed.backend === undefined && error?.code === "backend_transport_unavailable") {
      return writeNoBackendList();
    }
    return writeError(error, backend.profile);
  }
}
