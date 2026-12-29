/**
 * How the CLI waits for a control plane it started (local-backend.mjs) to
 * answer. A slower machine's new control plane can take longer than 4 s to
 * open or migrate its store (#1976), so the wait lasts until 4 s after that
 * process was last seen running, and 15 s in all. One that exits because
 * another process holds its generation leaves that owner 4 s to answer. The
 * app gives `dure backend activate` 30 s in all. A serve that exits with the
 * generation-running status (#2119) lost to a live owner that may still be
 * migrating, so it waits the full 15 s, as it would for a running process.
 */
import { randomUUID } from "node:crypto";
import { closeSync, openSync, readFileSync, readSync, unlinkSync } from "node:fs";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { retryWhileHeld } from "./owner-file.mjs";
import { spawn } from "./program-launch.mjs";

export const SERVICE_POLL_MS = 40;
/** How long a backend has to answer before it counts as silent. One that hung
 * still accepts the connection and never answers, so without a limit of its
 * own the CLI would wait out the profile's, far past the app's 30 s. Silence
 * proves nothing by itself: whatever follows needs the generation lock. */
export const SERVICE_ANSWER_MS = 3_000;
const EXITED_SERVICE_READY_MS = 4_000;
const SERVICE_READY_MS = 15_000;

export function serviceStartLimitMs(platform = process.platform) {
  return platform === "win32" ? 20_000 : SERVICE_READY_MS;
}

/** What `dure-control-plane serve` exits with when its generation already
 * runs under another process. dure-app-protocol embeds the same integer. */
export const GENERATION_RUNNING_STATUS = JSON.parse(
  readFileSync(new URL("./service-generation-running-status.json", import.meta.url), "utf8"),
);

export function wait(durationMs) {
  return new Promise((resolve) => setTimeout(resolve, durationMs));
}

/** The `startedProcess` of a service that ran before this CLI came. */
export const ALREADY_RUNNING = Object.freeze({
  exitStatus: () => null, running: () => true, startFailure: () => null,
});

const START_REPORT_BYTES = 4_096;
const START_FAILURE = /^dure-control-plane: (.+)$/mu;
const HOST_SERVICE_LAUNCH_SCHEMA_VERSION = 1;
const HOST_SERVICE_LAUNCH_TIMEOUT_MS = 2_000;
const MAX_HOST_REPLY_BYTES = 64 * 1024;

/** A new service's stderr. Windows keeps its name until the open handles
 * are released; the Unix Host service launcher also opens it by path. Close
 * our handle on exit, successful handoff or timeout. */
export function openStartReport(
  directory = tmpdir(),
  platform = process.platform,
  { keepPath = platform === "win32" } = {},
) {
  const path = join(directory, `dure-backend-start-${randomUUID()}`);
  let fd;
  try {
    fd = openSync(path, "wx+", 0o600);
    if (!keepPath) unlinkSync(path);
    return { fd, path: keepPath ? path : null };
  } catch {
    if (fd !== undefined) closeSync(fd);
    return null;
  }
}

function closeReport(report) {
  if (!report) return;
  closeSync(report.fd);
  if (report.path) {
    try {
      retryWhileHeld(() => unlinkSync(report.path));
    } catch {
      // Best effort if the service still has stderr open at the deadline.
    }
  }
}

function takeStartFailure(report) {
  try {
    const bytes = Buffer.alloc(START_REPORT_BYTES);
    const text = bytes.toString("utf8", 0, readSync(report.fd, bytes, 0, bytes.length, 0));
    return START_FAILURE.exec(text)?.[1].replace(/\p{C}+/gu, " ").trim().slice(0, 300) || null;
  } catch {
    return null;
  } finally {
    closeReport(report);
  }
}

function createStartedHandle(processId, initialReport = null, onClose = null) {
  let running = true;
  let exitStatus = null;
  let startFailure = null;
  let report = initialReport;
  const finish = (code = null) => {
    running = false;
    if (code !== null) exitStatus = code;
    if (report !== null) startFailure = takeStartFailure(report);
    report = null;
  };
  return {
    finish,
    handle: {
      processId,
      closeReport() {
        closeReport(report);
        report = null;
        onClose?.();
      },
      exitStatus: () => exitStatus,
      running: () => running,
      startFailure: () => (exitStatus === GENERATION_RUNNING_STATUS ? null : startFailure),
    },
  };
}

/** `{ processId, running, exitStatus, startFailure }` for a spawned `child`:
 * its process, whether that still runs, the status it exited with (null while
 * it runs or if it never started), and why it says in its `report` (from
 * `openStartReport`) that it could not start. One whose generation another
 * process runs has no failure. */
export function startedProcess(child, report = null) {
  const { finish, handle } = createStartedHandle(child.pid, report);
  child.on("error", () => finish());
  child.on("exit", (code) => finish(code));
  return handle;
}

function currentWorkingDirectory() {
  try {
    return process.cwd();
  } catch {
    return undefined;
  }
}

function spawnServiceViaHost(
  socketPath,
  executable,
  argv,
  options,
  platform = process.platform,
) {
  if (platform === "win32" || typeof socketPath !== "string" || !isAbsolute(socketPath)) {
    return Promise.resolve(null);
  }
  const report = openStartReport(resolve(tmpdir()), platform, { keepPath: true });
  return new Promise((resolveLaunch) => {
    let socket;
    let settled = false;
    let buffer = "";
    let activeReport = report;
    let finishStarted = null;

    const finishFallback = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket?.destroy();
      closeReport(activeReport);
      activeReport = null;
      resolveLaunch(null);
    };

    const timer = setTimeout(finishFallback, HOST_SERVICE_LAUNCH_TIMEOUT_MS);
    timer.unref?.();

    const handleLine = (line) => {
      let message;
      try {
        message = JSON.parse(line);
      } catch {
        if (!settled) finishFallback();
        return;
      }
      if (!settled) {
        if (
          message?.schemaVersion === HOST_SERVICE_LAUNCH_SCHEMA_VERSION &&
          message?.ok === true &&
          Number.isInteger(message.pid) &&
          message.pid > 0
        ) {
          settled = true;
          clearTimeout(timer);
          socket.unref();
          const created = createStartedHandle(message.pid, activeReport, () => socket.destroy());
          activeReport = null;
          finishStarted = created.finish;
          resolveLaunch(created.handle);
        } else {
          finishFallback();
        }
        return;
      }
      if (
        message?.schemaVersion === HOST_SERVICE_LAUNCH_SCHEMA_VERSION &&
        Object.hasOwn(message, "exited")
      ) {
        finishStarted?.(typeof message.exited === "number" ? message.exited : null);
        socket.destroy();
      }
    };

    try {
      socket = createConnection(socketPath);
    } catch {
      finishFallback();
      return;
    }
    socket.setEncoding("utf8");
    socket.on("error", () => {
      if (!settled) finishFallback();
    });
    socket.on("close", () => {
      if (!settled) finishFallback();
    });
    socket.on("data", (chunk) => {
      buffer += chunk;
      if (!settled && buffer.length > MAX_HOST_REPLY_BYTES) {
        finishFallback();
        return;
      }
      let newline;
      while ((newline = buffer.indexOf("\n")) !== -1) {
        const line = buffer.slice(0, newline);
        buffer = buffer.slice(newline + 1);
        if (line) handleLine(line);
      }
    });
    socket.on("connect", () => {
      socket.write(
        `${JSON.stringify({
          schemaVersion: HOST_SERVICE_LAUNCH_SCHEMA_VERSION,
          executable,
          argv,
          cwd: options?.cwd ?? currentWorkingDirectory() ?? null,
          env: options?.env ?? {},
          stderrPath: activeReport?.path ?? null,
        })}\n`,
      );
    });
  });
}

/** Starts a service that outlives this CLI; its `startedProcess`.
 * When `hostLaunchSocket` points to a Unix managed Host's normal-priority
 * launcher, asks that Host to start the service so the backend (and standalone
 * terminals it launches) do not inherit the managed session's lowered priority. */
export async function spawnService(executable, argv, options, hostLaunchSocket = null) {
  const viaHost = await spawnServiceViaHost(hostLaunchSocket, executable, argv, options);
  if (viaHost) return viaHost;
  const report = openStartReport();
  try {
    const child = spawn(executable, argv, {
      ...options, detached: true, stdio: ["ignore", "ignore", report?.fd ?? "ignore"], windowsHide: true,
    });
    child.unref();
    return startedProcess(child, report);
  } catch (error) {
    closeReport(report);
    throw error;
  }
}

/** Why the service that `started` could not start. Nothing is said to have
 * failed once another start changed the descriptor this one set out from:
 * that one is what runs, and the next command joins it. */
export function startFailure(started, descriptorBefore, descriptorNow) {
  return isDeepStrictEqual(descriptorBefore, descriptorNow) ? started.startFailure() : null;
}

/** What `observe` returns once it returns a service, or null when the one
 * `started` (from `startedProcess`) is still not ready at its deadline.
 * `observe` is given `remainingMs()`, what is left of the longest wait. */
export async function untilServiceReady(
  started,
  observe,
  { now = Date.now, sleep = wait, platform = process.platform } = {},
) {
  const limit = started === ALREADY_RUNNING ? SERVICE_READY_MS : serviceStartLimitMs(platform);
  const startedAtMs = now();
  let runningAtMs = startedAtMs;
  const ownerHeld = () => started.exitStatus?.() === GENERATION_RUNNING_STATUS;
  const remainingMs = () => Math.max(1, startedAtMs + limit - now());
  try {
    for (;;) {
      await sleep(SERVICE_POLL_MS);
      if (started.running()) runningAtMs = now();
      const service = await observe(remainingMs);
      if (service) return service;
      const nowMs = now();
      if (
        nowMs - startedAtMs >= limit ||
        (!ownerHeld() && nowMs - runningAtMs >= EXITED_SERVICE_READY_MS)
      ) {
        return null;
      }
    }
  } finally {
    started.closeReport?.();
  }
}
