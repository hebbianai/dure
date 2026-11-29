#!/usr/bin/env node
// dure — Dure 에이전트를 외부(터미널/스크립트)에서 제어하는 CLI.
// Legacy agent control commands may read the app's ~/.dure/agents.json
// projection. Backend-native session and orchestration commands resolve their
// own exact identities and do not make the app registry an authority.
// 의존성 없음(Node 내장만 사용).

import {
  readFileSync,
  writeSync,
  writeFileSync,
  readdirSync,
  existsSync,
  mkdirSync,
} from "node:fs";
import { homedir } from "node:os";
import { basename, join, dirname, isAbsolute, relative, sep, resolve as resolvePath } from "node:path";
import { fileURLToPath } from "node:url";
import { spawn, spawnSync } from "node:child_process";
import { createInterface } from "node:readline/promises";
import { randomUUID } from "node:crypto";
import { parseOpts } from "./lib/cli-options.mjs";
import { CHILD_RESULT_NOTIFY_MODES } from "./lib/run-child-results.mjs";
import { assertNoConversationProjectOptions } from "./lib/conversation-project-options.mjs";
import { appControlDirectory, appRootDirectory, loadAppControlDescriptor } from "./lib/app-control-location.mjs";
import { agentDisplayName, agentsInSession, matchingAgents } from "./lib/client-registry.mjs";
import {
  approvedOrchestrationIntegrationRefreshProviders,
  inspectOrchestrationIntegrations,
  runOrchestrationIntegrationAction,
} from "./lib/orchestration-integration.mjs";
import { runRemoteOrchestrationIntegration } from "./lib/orchestration-integration-remote.mjs";
import {
  createDiagnosticReport,
  evaluateDiagnosticCheck,
  formatDiagnosticReport,
  formatVersion,
  inspectAppRuntime,
  inspectCliIdentity,
  parseDiagnosticRequirements,
  supportsHmuxCapability,
} from "./lib/runtime-diagnostics.mjs";
import { inspectHubRuns } from "./lib/hub-run-records.mjs";
import {
  inspectRuntimeIdentity,
  permissionAttributionHint,
  readProcessTable,
  readResponsibleProcessId,
} from "./lib/app-bundle-identity.mjs";
import { parsePlainInteractiveSsh } from "./lib/ssh-command.mjs";
import { runBoundedCommand } from "./lib/bounded-command.mjs";
import { captureLocalScreen, SessionCaptureError } from "./lib/local-session-read.mjs";
import {
  backendHealthExitCode,
  collectBackendStatus,
  DEFAULT_BACKEND_DEADLINE_MS,
  formatBackendStatus,
  MAX_BACKEND_DEADLINE_MS,
} from "./lib/backend-status.mjs";
import {
  DEFAULT_ORCHESTRATION_STATUS_CACHE_MS,
  DEFAULT_ORCHESTRATION_STATUS_TIMEOUT_MS,
  MAX_ORCHESTRATION_STATUS_CACHE_MS,
  MAX_ORCHESTRATION_STATUS_TIMEOUT_MS,
  runOrchestrationStatusFromCli,
} from "./lib/orchestration-status-command.mjs";
import {
  CLIENT_PRESENTATION_HELP,
  clientPresentationErrorReport,
  clientPresentationExitCode,
  clientPresentationJsonRequested,
  clientPresentationRequestedCommand,
  clientSpaceIdentityPayload,
  formatClientPresentationReceipt,
  runClientPresentationCommand,
} from "./lib/client-presentation-command.mjs";
import {
  requestAppControl as requestAppControlRequest,
} from "./lib/app-control-client.mjs";
import { loopbackFetch } from "./lib/loopback-fetch.mjs";
import { runPerformanceCommand } from "./lib/performance-report.mjs";
import { bindBundledDureRuntime } from "./lib/dure-cli-bundled-runtime.mjs";
import { CommandExit, runEntryPoint } from "./lib/process-exit.mjs";
import { controllableHmuxBinding, managedInputFenceJson } from "./lib/managed-input-binding.mjs";
import {
  installSkill,
  inspectSkills,
  providerTargets,
  removeSkill,
} from "./lib/skill-install.mjs";

const CLI_COMMAND = "dure";
const CLI_SCRIPT_PATH = fileURLToPath(import.meta.url);
const DEPRECATED_COMMANDS = new Set(["hebbian-ade", "hebbian-ide"]);
const invocationArguments = process.argv.slice(2);
const invocationOptions = parseOpts(invocationArguments.slice(1));
const checkpointHookInvocation =
  (invocationArguments[0] === "checkpoint" ||
    invocationArguments[0] === "comment") &&
  invocationOptions.hookJson === true;
const invokedCommand =
  process.env.DURE_INVOKED_AS?.trim() || basename(process.argv[1] || "");
const MINIMUM_MANAGED_READ_HMUX_VERSION = [0, 2, 2];
const MANAGED_READ_HMUX_CAPABILITY = "bounded_screen_read_v1";
const MANAGED_INPUT_HMUX_CAPABILITY = "semantic_command_input_v1";
// `hmux command-input --draft-guard-wait-ms`: one Host transaction that is
// refused, unwritten, while the target terminal holds an unsubmitted draft.
const MANAGED_INPUT_DRAFT_GUARD_HMUX_CAPABILITY = "draft_guarded_command_input_v1";
const APP_INPUT_DRAFT_GUARD_CAPABILITY = "hmux.input.draft_guard_v1";
const MANAGED_INPUT_CAPABILITY_TIMEOUT_MS = 2_500;
// Native command input owns a ten-second receipt deadline after attachment.
// Leave time for discovery/handshake and for its typed outcome to reach stdout.
const MANAGED_INPUT_TIMEOUT_MS = 15_000;
const COMPATIBILITY_DIAGNOSTIC_TIMEOUT_MS = 750;
const PROVIDER_TRANSCRIPT_APP_CAPABILITY = "provider_transcript.read_v1";
const PROVIDER_TRANSCRIPT_RESPONSE_BYTES = 32 * 1024 * 1024;
// CLI and MCP share app-home and channel selection; legacy homes are import inputs only.
const DURE_ROOT = appRootDirectory();
const APP_CHANNEL =
  process.env.DURE_APP_CHANNEL ?? process.env.HEBBIAN_APP_CHANNEL ?? "stable";
const appChannelIsValid = /^[a-z0-9-]{1,64}$/.test(APP_CHANNEL);
const APP_CONTROL_DIR =
  !appChannelIsValid ? DURE_ROOT : appControlDirectory();
const REG = join(APP_CONTROL_DIR, "agents.json");

/** Runs before every command, inside the entry point so a refusal still
 * leaves through normal teardown after the payload has been hashed. */
function prepareInvocation() {
  bindBundledDureRuntime(CLI_SCRIPT_PATH);
  if (DEPRECATED_COMMANDS.has(invokedCommand) && !checkpointHookInvocation) {
    process.stderr.write(
      `[deprecated] ${invokedCommand} is deprecated; use dure instead.\n`,
    );
  }
  if (
    !appChannelIsValid &&
    invocationArguments[0] !== "hooks" &&
    !checkpointHookInvocation
  ) {
    fail("DURE_APP_CHANNEL may contain only lowercase letters, digits, and hyphens.");
  }
}

function loadRegistry() {
  try {
    return JSON.parse(readFileSync(REG, "utf8"));
  } catch {
    fail(
      `Cannot read the agent registry: ${REG}\n` +
        `Launch the Dure app once to create it.`,
    );
  }
}

function loadRegistryOptional() {
  try {
    return JSON.parse(readFileSync(REG, "utf8"));
  } catch {
    return undefined;
  }
}

/** Ends the command with status 1. It unwinds to the entry point instead of
 * calling process.exit(), so a catch that can see it must rethrow it. */
function fail(msg) {
  // Colour only an interactive terminal; the app and scripts read stderr verbatim.
  process.stderr.write(
    process.stderr.isTTY ? `\x1b[31m${msg}\x1b[0m\n` : `${msg}\n`,
  );
  throw new CommandExit(1);
}

/** 이름(또는 project/name)으로 에이전트 하나를 특정 */
function resolve(reg, query) {
  if (!query) fail("An agent name is required.");
  const matches = matchingAgents(reg, query);
  if (matches.length === 0)
    fail(
      `Agent '${query}' was not found in channel '${APP_CHANNEL}'. List agents with: ${CLI_COMMAND} ls. ` +
      `Check the selected app with: ${CLI_COMMAND} diagnostics --json`,
    );
  if (matches.length > 1)
    fail(
      `Multiple agents match '${query}'. Specify project/name or a session ID:\n` +
        matches
          .map((a) => `  ${a.project}/${agentDisplayName(a)} (${a.sessionId})`)
          .join("\n"),
    );
  return matches[0];
}

function resolveReadTarget(reg, query) {
  if (!query) fail("An Agent name or Hmux session identity is required.");
  const matches = matchingAgents(reg, query);
  if (matches.length > 1) {
    fail(
      `'${query}' matches multiple Agents; use project/name or a session ID:\n` +
        matches
          .map((agent) =>
            `  ${agent.project}/${agentDisplayName(agent)} (${agent.sessionId})`,
          )
          .join("\n"),
    );
  }
  return matches[0] ?? query;
}

function run(argv, { capture = false, timeoutMs } = {}) {
  const r = spawnSync(argv[0], argv.slice(1), {
    encoding: "utf8",
    stdio: capture ? ["ignore", "pipe", "pipe"] : "inherit",
    timeout: capture ? timeoutMs ?? 8000 : undefined,
  });
  return r;
}

async function runSystemSsh(argv) {
  const child = spawn("/usr/bin/ssh", argv, { stdio: "inherit" });
  const status = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });
  if (process.stdin.isTTY && process.stdout.isTTY) {
    // A dropped SSH connection can leave the remote application's Kitty
    // keyboard stack active. Restore shell key encoding only after SSH exits;
    // never add terminal controls to a pipe or redirected command output.
    try {
      writeSync(process.stdout.fd, "\x1b[<999u\x1b[=0u");
    } catch {
      // A closed terminal must not replace SSH's exit status or signal.
    }
  }
  if (status.signal) {
    process.kill(process.pid, status.signal);
    return;
  }
  process.exitCode = status.code ?? 1;
}

async function cmdInternalSsh(argv) {
  const parsed = parsePlainInteractiveSsh(argv);
  const sourceSessionId = process.env.HMUX_SESSION_ID?.trim();
  const sourceWorkspaceId = process.env.HMUX_WORKSPACE_ID?.trim();
  if (
    parsed.kind !== "handoff" ||
    !sourceSessionId ||
    !sourceWorkspaceId
  ) {
    return runSystemSsh(argv);
  }
  const server = loadServer();
  if (!server) return runSystemSsh(argv);
  let response;
  try {
    response = await loopbackFetch(`http://127.0.0.1:${server.port}/hmux/remote-shell`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${server.token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        sourceSessionId,
        sourceWorkspaceId,
        argv,
        destination: parsed.destination,
        initialColumns: process.stdout.columns,
        initialRows: process.stdout.rows,
      }),
    });
  } catch (error) {
    fail(
      `Could not confirm whether the remote Dure Hmux request was applied: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  const body = await response.json().catch(() => ({}));
  if (response.ok && body?.ok === true) return;
  if (body?.fallback === true) return runSystemSsh(argv);
  fail(
    body?.error?.message ||
      body?.error ||
      `Remote Dure Hmux connection failed (${response.status})`,
  );
}

let hmuxCompatibilityInspection;
let hmuxManagedInputInspection;

function hmuxCommand() {
  const configured = process.env.DURE_HMUX_BIN?.trim();
  if (configured) return configured;
  if (APP_CHANNEL.startsWith("dev-")) {
    return join(
      homedir(),
      ".local",
      "share",
      "hmux",
      "channels",
      APP_CHANNEL,
      "bin",
      process.platform === "win32" ? "hmux.exe" : "hmux",
    );
  }
  return process.env.HEBBIAN_HMUX_BIN?.trim() || "hmux";
}

function commandSucceeded(result) {
  return result?.status === 0 || result?.kind === "success";
}

function commandDetail(result) {
  if (result?.kind === "timeout") return "capability probe timed out";
  if (result?.kind === "aborted") return "capability probe interrupted";
  if (result?.kind === "output_limit") return "capability probe output limit exceeded";
  return (
    result?.message ||
    result?.error?.message ||
    result?.stderr?.trim() ||
    result?.stdout?.trim() ||
    `capability probe exited ${result?.status ?? result?.code ?? "unknown"}`
  );
}

function createHmuxCompatibilityInspection(
  command,
  capabilityResult,
  versionResult,
) {
  let capabilityPayload;
  try {
    capabilityPayload = JSON.parse(capabilityResult.stdout || "");
  } catch {}
  const versionOutput =
    `${versionResult.stdout || ""}\n${versionResult.stderr || ""}`.trim();
  const version = versionOutput.match(/\bhmux\s+(\d+\.\d+\.\d+)\b/i)?.[1];
  return {
    command,
    compatible:
      commandSucceeded(capabilityResult) &&
      supportsHmuxCapability(capabilityPayload, MANAGED_READ_HMUX_CAPABILITY),
    managedInputCompatible:
      commandSucceeded(capabilityResult) &&
      supportsHmuxCapability(capabilityPayload, MANAGED_INPUT_HMUX_CAPABILITY),
    version,
    detail: commandDetail(capabilityResult),
  };
}

function parseBackendMilliseconds(value, { name, fallback, minimum }) {
  if (value === undefined) return fallback;
  if (!/^\d+$/.test(value)) {
    fail(`${name} must be an integer in the range ${minimum}..${MAX_BACKEND_DEADLINE_MS}.`);
  }
  const parsed = Number(value);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < minimum ||
    parsed > MAX_BACKEND_DEADLINE_MS
  ) {
    fail(`${name} must be an integer in the range ${minimum}..${MAX_BACKEND_DEADLINE_MS}.`);
  }
  return parsed;
}

function parseOrchestrationMilliseconds(
  value,
  { fallback, maximum, minimum, name },
) {
  if (value === undefined) return fallback;
  if (!/^\d+$/.test(value)) {
    fail(`${name} must be an integer in the range ${minimum}..${maximum}.`);
  }
  const parsed = Number(value);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < minimum ||
    parsed > maximum
  ) {
    fail(`${name} must be an integer in the range ${minimum}..${maximum}.`);
  }
  return parsed;
}

function cmdOrchestrationStatus(subcommand, opts) {
  if (
    (subcommand !== "status" && subcommand !== "health") ||
    opts.rest.length !== 1
  ) {
    fail(
      "Usage: dure orch <status|health> [--json] [--repo PATH] [--backend ID] [--timeout-ms N] [--cache-ms N]",
    );
  }
  const timeoutMs = parseOrchestrationMilliseconds(opts.timeoutMs, {
    fallback: DEFAULT_ORCHESTRATION_STATUS_TIMEOUT_MS,
    maximum: MAX_ORCHESTRATION_STATUS_TIMEOUT_MS,
    minimum: 1,
    name: "--timeout-ms",
  });
  const cacheMs = parseOrchestrationMilliseconds(opts.cacheMs, {
    fallback: DEFAULT_ORCHESTRATION_STATUS_CACHE_MS,
    maximum: MAX_ORCHESTRATION_STATUS_CACHE_MS,
    minimum: 0,
    name: "--cache-ms",
  });
  process.exitCode = runOrchestrationStatusFromCli({
    backend: opts.backendSpecified ? opts.backend : undefined,
    cacheMs,
    json: Boolean(opts.json),
    mode: subcommand,
    repository: opts.repo,
    timeoutMs,
  });
}

async function reportOrchestrationCommandFailure(error, opts) {
  const { BackendTransportError } = await import(
    "./lib/backend-transport.mjs"
  );
  const { orchestrationFailureDetail } = await import("./lib/orchestration-failure.mjs");
  // The MCP handler wraps a backend rejection with its guidance; report the
  // rejection's typed detail rather than the wrapper.
  const transportError =
    error instanceof BackendTransportError
      ? error
      : error?.cause instanceof BackendTransportError
        ? error.cause
        : null;
  const code =
    typeof error?.code === "string"
      ? error.code
      : "orchestration_request_failed";
  const message = error instanceof Error ? error.message : String(error);
  const detail = transportError
    ? orchestrationFailureDetail(transportError)
    : {
        code,
        ...(typeof error?.field === "string" ? { field: error.field } : {}),
        ...(typeof error?.disposition === "string" ? { disposition: error.disposition } : {}),
        message,
      };
  if (opts.json) {
    process.stderr.write(
      `${JSON.stringify({
        apiVersion: "dure.orchestration/v1",
        error: detail,
      })}\n`,
    );
  } else {
    const reason = [
      detail.remoteCode ?? detail.code,
      detail.reasonCode,
      detail.disposition,
    ].filter(Boolean).join(": ");
    process.stderr.write(`\x1b[31m${reason}: ${detail.message}\x1b[0m\n`);
  }
  process.exitCode = 2;
}

async function cmdOrchestrationInvoke(opts) {
  try {
    const { runOrchestrationInvokeFromCli } = await import(
      "./lib/orchestration-command.mjs"
    );
    const { selectBackendProfileForRequest } = await import(
      "./lib/local-backend.mjs"
    );
    await runOrchestrationInvokeFromCli({
      arguments_: opts.rest.slice(1),
      backend: opts.backend,
      backendSpecified: opts.backendSpecified,
      json: Boolean(opts.json),
      prepareBackendProfile: (explicitId) =>
        selectBackendProfileForRequest({
          cliScriptPath: CLI_SCRIPT_PATH,
          environment: process.env,
          explicitId,
        }),
    });
  } catch (error) {
    await reportOrchestrationCommandFailure(error, opts);
  }
}

async function cmdOrchestrationTool(opts) {
  try {
    const { runOrchestrationToolFromCli } = await import(
      "./lib/orchestration-tool-command.mjs"
    );
    const { isError } = await runOrchestrationToolFromCli({
      arguments_: opts.rest.slice(1),
      provider: opts.provider,
      json: Boolean(opts.json),
    });
    if (isError) process.exitCode = 2;
  } catch (error) {
    await reportOrchestrationCommandFailure(error, opts);
  }
}

async function cmdBackend(subcommand, opts) {
  if (subcommand === "reconcile" || subcommand === "activate") {
    if (
      opts.rest.length !== 1 ||
      (opts.backendSpecified && !opts.backend) ||
      opts.timeoutMs !== undefined ||
      opts.probeBudgetMs !== undefined
    ) {
      fail("Usage: dure backend <reconcile|activate> [--backend ID] [--json]");
    }
    const { runBackendReconcileFromCli } = await import(
      "./lib/backend-reconcile.mjs"
    );
    const { selectBackendProfileForRequest } = await import(
      "./lib/local-backend.mjs"
    );
    process.exitCode = await runBackendReconcileFromCli({
      explicitId: opts.backendSpecified ? opts.backend : undefined,
      json: Boolean(opts.json),
      prepareBackendProfile: (explicitId) =>
        selectBackendProfileForRequest({
          cliScriptPath: CLI_SCRIPT_PATH,
          environment: process.env,
          explicitId,
          activateCurrentBundle: subcommand === "activate",
        }),
    });
    return;
  }
  if (
    (subcommand !== "status" && subcommand !== "health") ||
    opts.rest.length !== 1
  ) {
    fail(
      "Usage: dure backend <status|health> [--json] [--timeout-ms N] [--probe-budget-ms N]",
    );
  }
  const deadlineMs = parseBackendMilliseconds(opts.timeoutMs, {
    name: "--timeout-ms",
    fallback: DEFAULT_BACKEND_DEADLINE_MS,
    minimum: 1,
  });
  const probeBudgetMs =
    opts.probeBudgetMs === undefined
      ? undefined
      : parseBackendMilliseconds(opts.probeBudgetMs, {
          name: "--probe-budget-ms",
          fallback: undefined,
          minimum: 0,
        });
  const report = await collectBackendStatus({
    environment: process.env,
    hmuxCommand: hmuxCommand(),
    deadlineMs,
    probeBudgetMs:
      probeBudgetMs === undefined
        ? undefined
        : Math.min(probeBudgetMs, deadlineMs),
    view: subcommand,
  });
  process.stdout.write(
    opts.json ? `${JSON.stringify(report)}\n` : `${formatBackendStatus(report)}\n`,
  );
  if (subcommand === "health") {
    process.exitCode = backendHealthExitCode(report);
  }
}

function inspectHmuxCompatibility() {
  if (hmuxCompatibilityInspection) return hmuxCompatibilityInspection;
  const command = hmuxCommand();
  const capabilityResult = run([command, "capabilities", "--json"], {
    capture: true,
  });
  const versionResult = run([command, "--version"], { capture: true });
  hmuxCompatibilityInspection = createHmuxCompatibilityInspection(
    command,
    capabilityResult,
    versionResult,
  );
  return hmuxCompatibilityInspection;
}

function inspectManagedInputCompatibility() {
  if (hmuxManagedInputInspection) return hmuxManagedInputInspection;
  const command = hmuxCommand();
  const result = run([command, "capabilities", "--json"], {
    capture: true,
    timeoutMs: MANAGED_INPUT_CAPABILITY_TIMEOUT_MS,
  });
  let payload;
  try {
    payload = JSON.parse(result.stdout || "");
  } catch {}
  hmuxManagedInputInspection = {
    managedInputCompatible:
      commandSucceeded(result) &&
      supportsHmuxCapability(payload, MANAGED_INPUT_HMUX_CAPABILITY),
    draftGuardCompatible:
      commandSucceeded(result) &&
      supportsHmuxCapability(payload, MANAGED_INPUT_DRAFT_GUARD_HMUX_CAPABILITY),
    detail: commandDetail(result),
  };
  return hmuxManagedInputInspection;
}

/** Whether this hmux can carry the requested input with its draft guard. */
function managedInputDirectCompatible(compatibility, draftGuard) {
  return compatibility.managedInputCompatible &&
    (!draftGuard || compatibility.draftGuardCompatible);
}

/** Actionable guidance for the two stable draft-guard refusal codes. */
function draftGuardGuidance(code, draftGuard) {
  if (code === "hmux_input_draft_pending") {
    return ` The target terminal is still reserved for its user` +
      `${draftGuard ? ` after waiting ${draftGuard.waitMs / 1000}s` : ""}, so nothing was sent:` +
      " either they typed text they have not submitted, or the agent there shows a question" +
      " or approval prompt, or another dialog, that only they should answer. The guard clears" +
      " when the user submits (presses Enter) or erases every typed character with Backspace," +
      " and when the agent moves past its prompt or dialog; input Dure cannot count stays a" +
      " draft until Enter." +
      " Retry later (raise --draft-wait to wait longer) or use --track to queue a durable" +
      " message. --ignore-draft writes anyway, even into an open prompt as its answer;" +
      " use it only when the user asks for that.";
  }
  if (code === "hmux_input_draft_guard_unavailable") {
    return " The target's Hmux runtime predates draft-guarded input, so Dure cannot rule out" +
      " unsubmitted user input there and nothing was sent. Restart or rehost the target session" +
      " to update its runtime, or resend with --ignore-draft to accept that the text may merge" +
      " with what the user is typing.";
  }
  return "";
}

async function inspectHmuxCompatibilityBounded(signal) {
  const command = hmuxCommand();
  const [capabilityResult, versionResult] = await Promise.all([
    runBoundedCommand([command, "capabilities", "--json"], {
      signal,
      timeoutMs: COMPATIBILITY_DIAGNOSTIC_TIMEOUT_MS,
    }),
    runBoundedCommand([command, "--version"], {
      signal,
      timeoutMs: COMPATIBILITY_DIAGNOSTIC_TIMEOUT_MS,
    }),
  ]);
  return createHmuxCompatibilityInspection(
    command,
    capabilityResult,
    versionResult,
  );
}

function managedReadCompatibilityMessage(inspection) {
  const installed = inspection.version
    ? `installed version ${inspection.version}`
    : `inspection failed: ${inspection.detail}`;
  return (
    `Managed Hmux reads require the ${MANAGED_READ_HMUX_CAPABILITY} capability` +
    ` (hmux >= ${MINIMUM_MANAGED_READ_HMUX_VERSION.join(".")})` +
    ` (${installed}, command: ${inspection.command}).\n` +
    `Update stable Hmux from the Dure root with \`pnpm hmux:install\`, or set ` +
    `DURE_HMUX_BIN to a compatible binary` +
    ` (HEBBIAN_HMUX_BIN remains a compatibility alias).`
  );
}

function currentCliIdentity() {
  return inspectCliIdentity({
    scriptPath: CLI_SCRIPT_PATH,
    invocationPath: process.argv[1],
    invokedAs: invokedCommand || CLI_COMMAND,
  });
}

function cmdVersion(opts) {
  const identity = currentCliIdentity();
  process.stdout.write(
    (opts.json
      ? JSON.stringify({
          schemaVersion: 1,
          command: identity.command,
          packageVersion: identity.packageVersion,
          buildId: identity.buildId,
          installation: identity.installation,
          binary: identity.resolvedPath,
        })
      : formatVersion(identity)) + "\n",
  );
}

/** Reads the local hub's run records; never starts or contacts the hub. */
async function inspectLocalHub() {
  try {
    const { localBackendRoot } = await import("./lib/local-backend.mjs");
    return inspectHubRuns({ backendRoot: localBackendRoot() });
  } catch {
    return { state: "unavailable" };
  }
}

async function cmdDiagnostics(opts) {
  if (opts.require !== undefined && !opts.check) {
    fail("--require must be used with diagnostics --check.");
  }
  let required = null;
  if (opts.check) {
    try {
      required = parseDiagnosticRequirements(opts.require);
    } catch (error) {
      fail(error instanceof Error ? error.message : String(error));
    }
  }
  const identity = currentCliIdentity();
  const app = await inspectAppRuntime({
    descriptorPath: join(APP_CONTROL_DIR, "server.json"),
  });
  const hmuxInspection = inspectHmuxCompatibility();
  const hub = await inspectLocalHub();
  const runtimeIdentity = inspectRuntimeIdentity({
    home: homedir(),
    appProcessId: ["running", "listener_failed"].includes(app.state) ? app.processId : null,
    sessionProcessId: process.pid,
    responsibleProcessId: readResponsibleProcessId(process.pid),
    controlDirectory: APP_CONTROL_DIR,
    processes: readProcessTable(),
  });
  const diagnosticReport = createDiagnosticReport({
    cli: identity,
    app,
    runtimeIdentity,
    selectedChannel: APP_CHANNEL,
    hub,
    hmux: {
      command: hmuxInspection.command,
      version: hmuxInspection.version ?? null,
      compatible: hmuxInspection.compatible,
      requiredCapability: MANAGED_READ_HMUX_CAPABILITY,
      minimumVersion: MINIMUM_MANAGED_READ_HMUX_VERSION.join("."),
    },
  });
  const report = required
    ? {
        ...diagnosticReport,
        check: evaluateDiagnosticCheck(diagnosticReport, required),
      }
    : diagnosticReport;
  process.stdout.write(
    (opts.json ? JSON.stringify(report) : formatDiagnosticReport(report)) + "\n",
  );
  if (report.check && !report.check.passed) process.exitCode = 1;
}

function targetName(agent) {
  return agent.kind === "ssh" ? agent.remoteTmux : agent.sessionId;
}

function localHmuxBinding(agent) {
  const binding = agent.runtimeBinding;
  return (binding?.runtime === "hmux_managed_v1" ||
    binding?.runtime === "hmux_standalone_v1") &&
    binding.source === "local" &&
    binding.hostId === "local" &&
    binding.sessionId === agent.sessionId
    ? binding
    : null;
}

function sendManagedInputDirect(binding, text, enter, draftGuard) {
  const expectedFenceJson = managedInputFenceJson(binding);
  if (!expectedFenceJson) {
    return {
      kind: "unavailable",
      detail:
        "The complete generation fence required for managed Hmux input is missing. Reopen the pane or migrate the session.",
    };
  }
  const result = run(
    [
      hmuxCommand(),
      "--json",
      "command-input",
      "--target",
      binding.sessionId,
      "--workspace",
      binding.workspaceId,
      "--expected-fence-json",
      expectedFenceJson,
      "--text",
      text,
      ...(enter === false ? [] : ["--submit"]),
      ...(draftGuard ? ["--draft-guard-wait-ms", String(draftGuard.waitMs)] : []),
    ],
    { capture: true, timeoutMs: MANAGED_INPUT_TIMEOUT_MS + (draftGuard?.waitMs ?? 0) },
  );
  if (result.status !== 0) {
    let failure;
    try {
      failure = JSON.parse(result.stdout || "");
    } catch {}
    const code =
      typeof failure?.error?.code === "string" ? failure.error.code : null;
    const detail = code
      ? `${code}: ${failure.error.message || "Managed Hmux input was rejected"}` +
        (typeof failure.error.deliveryState === "string" ? ` (deliveryState=${failure.error.deliveryState})` : "") +
        draftGuardGuidance(code, draftGuard)
      : result.error?.code === "ETIMEDOUT"
        ? `hmux_command_input_process_timeout: stage=process_watchdog deadlineMs=${MANAGED_INPUT_TIMEOUT_MS + (draftGuard?.waitMs ?? 0)} deliveryState=outcome_unknown. ` +
          "Hmux did not return a final receipt; the message may already have reached the terminal. " +
          "Inspect the target with dure read and dure inspect before sending again. Input was not retried."
      : result.stderr?.trim() ||
        result.error?.message ||
        `Managed Hmux input command exited with status ${result.status ?? "unknown"}`;
    // Only Hmux's own exit verdict, before anything was written, lets a
    // caller follow the Agent elsewhere; see failDirectInput.
    const exited = code === "hmux_session_exited" && failure.error.deliveryState === "not_written";
    return { kind: "failed", detail, ...(exited ? { sessionExited: true } : {}) };
  }
  let payload;
  try {
    payload = JSON.parse(result.stdout || "");
  } catch {
    return {
      kind: "failed",
      detail: "The managed Hmux input command did not return a valid JSON receipt.",
    };
  }
  if (
    payload?.ok !== true ||
    !validSemanticCommandInputReceipt(
      payload.receipt,
      text,
      enter !== false,
      binding.stopFence.terminalEpoch,
      Boolean(draftGuard),
    )
  ) {
    return {
      kind: "failed",
      detail: "Managed Hmux input did not return a final written_to_pty receipt.",
    };
  }
  return {
    kind: "success",
    input: {
      sessionId: binding.sessionId,
      workspaceId: binding.workspaceId,
      receipt: payload.receipt,
    },
  };
}

/** An ordinary receipt has text then submit as consecutive records; a
 * draft-guarded receipt is one atomic Host record shared by both. A guarded
 * request to a Host without the guard returns an ordinary receipt marked
 * `draftGuarded: false`. */
function validSemanticCommandInputReceipt(
  receipt,
  text,
  submit,
  expectedTerminalEpoch,
  guardRequested = false,
) {
  const atomic = guardRequested && receipt?.draftGuarded !== false;
  const writtenRecordId = (value) =>
    value?.state === "written_to_pty" &&
    typeof value.recordId === "string" &&
    /^[1-9][0-9]*$/.test(value.recordId)
      ? BigInt(value.recordId)
      : null;
  const textRecordId = writtenRecordId(receipt?.text);
  const submitRecordId = writtenRecordId(receipt?.submit);
  return (
    typeof receipt?.terminalEpoch === "string" &&
    receipt.terminalEpoch.length > 0 &&
    (expectedTerminalEpoch === undefined ||
      receipt.terminalEpoch === expectedTerminalEpoch) &&
    (text.length > 0 ? textRecordId !== null : receipt.text == null) &&
    (submit ? submitRecordId !== null : receipt.submit == null) &&
    (atomic ? receipt.atomic === true : receipt.atomic == null) &&
    (guardRequested
      ? receipt.draftGuarded === undefined || receipt.draftGuarded === atomic
      : receipt.draftGuarded == null) &&
    (textRecordId === null ||
      submitRecordId === null ||
      submitRecordId === (atomic ? textRecordId : textRecordId + 1n))
  );
}

async function capture(reg, target, lines, signal, opts = {}) {
  const binding = typeof target === "string" ? null : localHmuxBinding(target);
  if (typeof target !== "string" && !binding) {
    // The legacy session daemon is retired (2026-08-16). Remote managed reads
    // need an hmux-native path and are a tracked follow-up.
    throw new SessionCaptureError(
      "unsupported_runtime",
      "This agent session does not use a local Hmux runtime and cannot be read through the CLI. The legacy session daemon has been retired.",
    );
  }
  if (binding && opts.workspace && opts.workspace !== binding.workspaceId) {
    throw new SessionCaptureError("invalid", "--workspace does not match the selected Agent session");
  }
  return captureLocalScreen({
    command: hmuxCommand(),
    sessionId: binding?.sessionId ?? target,
    workspaceId: binding?.workspaceId ?? opts.workspace,
    lines,
    json: Boolean(opts.json),
    deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
    signal,
    inspectCompatibility: inspectHmuxCompatibilityBounded,
    compatibilityMessage: managedReadCompatibilityMessage,
  });
}

function captureInterruption() {
  const controller = new AbortController();
  let interrupted = false;
  const onInterrupt = () => {
    interrupted = true;
    controller.abort();
  };
  process.once("SIGINT", onInterrupt);
  return {
    dispose: () => process.removeListener("SIGINT", onInterrupt),
    interrupted: () => interrupted,
    signal: controller.signal,
  };
}

function delay(milliseconds, signal) {
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const timer = setTimeout(done, milliseconds);
    signal.addEventListener("abort", done, { once: true });
    function done() {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    }
  });
}

/** Registry input that Hmux refused because the Session exited is thrown
 * with tracked send's exit code, so `dure send` can follow the Agent to its
 * current Session. Every other failure ends the command. */
function failDirectInput(direct, binding) {
  if (direct.sessionExited) {
    throw Object.assign(new Error(direct.detail), {
      code: "dure_send_session_exited",
      sessionId: binding.sessionId,
    });
  }
  fail(direct.detail);
}

async function sendExactSession(sessionId, text, opts) {
  if (opts.backendSpecified || process.env.DURE_BACKEND_PROFILE?.trim()) {
    fail("Exact Session input currently requires the local Hmux runtime; --backend is not supported.");
  }
  if (opts.idempotencyKey !== undefined || opts.windowLabel !== undefined) {
    fail("--idempotency-key and --window-label require a registered Agent and the app broker.");
  }
  const { resolveLocalManagedInputBinding } = await import("./lib/exact-session-input.mjs");
  let binding;
  try {
    binding = await resolveLocalManagedInputBinding({
      hmuxCommand: hmuxCommand(), sessionId, workspaceId: opts.workspace,
      channel: APP_CHANNEL,
      ...(opts.deadlineMs === undefined ? {} : { deadlineMs: Number(opts.deadlineMs) }),
    });
  } catch (error) { fail(error.message); }
  const compatibility = inspectManagedInputCompatibility();
  if (!compatibility.managedInputCompatible) {
    fail(`Exact Session input requires the ${MANAGED_INPUT_HMUX_CAPABILITY} capability. Update the selected Hmux runtime.`);
  }
  // An hmux from before the guard still delivers, as input did before it.
  const guarded = managedInputDirectCompatible(compatibility, opts.draftGuard);
  const direct = sendManagedInputDirect(binding, text, opts.enter, guarded ? opts.draftGuard : null);
  if (direct.kind !== "success") fail(direct.detail);
  return guarded ? direct.input : { ...direct.input, unguardedReason: "hmux" };
}

async function sendText(
  reg,
  agent,
  text,
  enter,
  windowLabel,
  requestedIdempotencyKey,
  draftGuard,
) {
	if (agent.interactionProfile != null) {
		const { sendStructuredAgentInput } = await import("./lib/structured-agent-input.mjs");
		try {
			return await sendStructuredAgentInput({
				agent, text, enter, windowLabel,
				idempotencyKey: requestedIdempotencyKey, descriptor: loadServer(),
			});
		} catch (error) {
			fail(error instanceof Error ? error.message : String(error));
		}
	}
  const binding = controllableHmuxBinding(agent);
  if (binding) {
    if (
      requestedIdempotencyKey !== undefined &&
      !/^[A-Za-z0-9_.-]{1,128}$/.test(requestedIdempotencyKey)
    ) {
      fail(
        "--idempotency-key must contain 1–128 ASCII letters, digits, hyphens, underscores, or periods.",
      );
    }
    if (
      binding.source === "local" &&
      binding.runtime === "hmux_managed_v1" &&
      managedInputFenceJson(binding) &&
      requestedIdempotencyKey === undefined
    ) {
      const compatibility = inspectManagedInputCompatibility();
      if (managedInputDirectCompatible(compatibility, draftGuard)) {
        const direct = sendManagedInputDirect(binding, text, enter, draftGuard);
        if (direct.kind === "success") return direct.input;
        failDirectInput(direct, binding);
      }
    }
    const srv = loadServer();
    if (!srv) {
      if (requestedIdempotencyKey !== undefined) {
        fail(
          "Input with --idempotency-key requires the current app broker. Direct input without the app does not automatically retry indeterminate outcomes.",
        );
      }
      if (binding.source === "ssh") {
        fail("Remote Hmux input requires a Dure app server to verify the exact fence.");
      }
      if (binding.runtime === "hmux_managed_v1") {
        const compatibility = inspectManagedInputCompatibility();
        if (!compatibility.managedInputCompatible) {
          fail(
            `Managed input without the app requires the ${MANAGED_INPUT_HMUX_CAPABILITY} capability. ` +
              `Update Hmux with \`pnpm hmux:install\` from the Dure repository root.`,
          );
        }
      }
      // Reached with a guard only when this hmux predates it; deliver as
      // input did before the guard rather than refusing.
      if (
        draftGuard &&
        binding.runtime === "hmux_managed_v1" &&
        managedInputFenceJson(binding) &&
        inspectManagedInputCompatibility().managedInputCompatible
      ) {
        const direct = sendManagedInputDirect(binding, text, enter, null);
        if (direct.kind !== "success") failDirectInput(direct, binding);
        return { ...direct.input, unguardedReason: "hmux" };
      }
      fail("The app server was not found. Reopen or migrate this legacy Hmux binding.");
    }
    // An app from before the guard would ignore it; send ordinary input.
    const appGuards = Array.isArray(srv.capabilities) &&
      srv.capabilities.includes(APP_INPUT_DRAFT_GUARD_CAPABILITY);
    const appDraftGuard = appGuards ? draftGuard : null;
    const idempotencyKey = requestedIdempotencyKey ?? randomUUID();
    const body = {
      target: {
        schemaVersion: 1,
        targetPanelId: `agent:${agent.id}`,
        hostId: binding.hostId,
        sessionId: binding.sessionId,
        workspaceId: binding.workspaceId,
      },
      text,
      enter: enter !== false,
      idempotencyKey,
    };
    if (appDraftGuard) body.draftGuardWaitMs = appDraftGuard.waitMs;
    if (windowLabel) body.windowLabel = windowLabel;
    const request = async () => {
      try {
        const res = await loopbackFetch(`http://127.0.0.1:${srv.port}/hmux/input`, {
          method: "POST",
          headers: {
            Authorization: `Bearer ${srv.token}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify(body),
        });
        return {
          res,
          response: await res.json().catch(() => null),
        };
      } catch (error) {
        return {
          error: error instanceof Error ? error : new Error(String(error)),
        };
      }
    };
    const attempt = await request();
    if (attempt.error) {
      fail(
        `App server request failed: ${attempt.error.message} (idempotency key: ${idempotencyKey}). Run dure diagnostics --json for the selected channel and session-preserving recovery. Delivery is uncertain; inspect before resending.`,
      );
    }
    const { res, response } = attempt;
    if (!res.ok || !response?.ok) {
      const code = typeof response?.error?.code === "string" ? response.error.code : "";
      const guidance = draftGuardGuidance(code, appDraftGuard);
      fail(
        `${guidance ? `${code}: ` : ""}${response?.error?.message || `Managed Hmux input was rejected (HTTP ${res.status})`} (idempotency key: ${idempotencyKey})${guidance}`,
      );
    }
    if (
      !validSemanticCommandInputReceipt(
        response.input?.receipt,
        text,
        enter !== false,
        undefined,
        Boolean(appDraftGuard),
      )
    ) {
      fail(
        `The app server did not return a semantic written_to_pty receipt. The outcome is indeterminate and was not automatically retried. (idempotency key: ${idempotencyKey})`,
      );
    }
    return draftGuard && !appGuards
      ? { ...response.input, unguardedReason: "app" }
      : response.input;
  }

  // The legacy daemon send path is retired (2026-08-16): every deliverable
  // agent is hmux-bound and handled above — anything else fails visibly.
  fail(
    "This agent session does not use an Hmux runtime and cannot receive input. The legacy session daemon has been retired.",
  );
  return null;
}

// ---------- 명령 ----------

/** A managed Session is authoritative; hints cannot replace an unknown owner. */
function resolveSelf(reg, opts) {
  const managed = process.env.HMUX_SESSION_ID;
  const legacy = process.env.HEBBIAN_SESSION;
  if (managed && legacy && managed !== legacy) {
    failWhoami("dure_whoami_session_conflict", "Managed and legacy session identities disagree. Inspect the current session; no agent was selected.", opts.json);
  }
  const sess = managed || legacy;
  const unique = (matches, source) => {
    if (matches.length !== 1) {
      failWhoami(`dure_whoami_${source}_${matches.length === 0 ? "unregistered" : "ambiguous"}`,
        `Could not identify one agent from ${source}. Check dure diagnostics --json and dure ls; no other identity was substituted.`, opts.json);
    }
    return { agent: matches[0], source };
  };
  if (sess) {
    return unique(agentsInSession(reg, sess), "session");
  }
  if (opts.agent) return unique(matchingAgents(reg, opts.agent), "explicit_agent");
  if (process.env.HEBBIAN_AGENT) {
    return unique(reg.agents.filter(
      (x) =>
        x.name === process.env.HEBBIAN_AGENT ||
        agentDisplayName(x) === process.env.HEBBIAN_AGENT,
    ), "legacy_agent");
  }
  const cwd = process.cwd();
  const candidates = reg.agents.filter((agent) => {
    if (typeof agent.worktree !== "string" || !isAbsolute(agent.worktree)) return false;
    const child = relative(agent.worktree, cwd);
    return child === "" || (!isAbsolute(child) && child !== ".." && !child.startsWith(`..${sep}`));
  });
  const depth = Math.max(...candidates.map((agent) => resolvePath(agent.worktree).length));
  return unique(candidates.filter((agent) => resolvePath(agent.worktree).length === depth), "worktree");
}

function failWhoami(code, message, json) {
  if (json) {
    process.stderr.write(
      `${JSON.stringify({ schemaVersion: 1, code, message })}\n`,
    );
    throw new CommandExit(1);
  }
  fail(`${code}: ${message}`);
}

function resolveStrictSessionIdentity(reg, sessionId, json) {
  if (
    typeof sessionId !== "string" ||
    sessionId !== sessionId.trim() ||
    !sessionId ||
    Buffer.byteLength(sessionId, "utf8") > 512 ||
    /[\u0000-\u001f\u007f]/.test(sessionId) ||
    !Array.isArray(reg?.agents)
  ) {
    failWhoami(
      "dure_whoami_strict_session_invalid",
      "strict whoami requires one canonical session ID and a valid registry",
      json,
    );
  }
  const matches = reg.agents.filter((agent) => agent?.sessionId === sessionId);
  // No match means this session is not an agent at all — a plain shell pane,
  // or a terminal the user opened. That is a different answer from "more than
  // one agent claims this session", and only the latter is unsafe to resolve.
  if (matches.length === 0) {
    failWhoami(
      "dure_whoami_strict_session_unregistered",
      `no registry agent owns this session: ${sessionId}`,
      json,
    );
  }
  if (matches.length !== 1) {
    failWhoami(
      "dure_whoami_strict_session_ambiguous",
      `strict whoami requires exactly one registry session: ${sessionId}`,
      json,
    );
  }
  const agent = matches[0];
  if (agent.kind !== "pty") {
    failWhoami(
      "dure_whoami_strict_transport_unsupported",
      "strict whoami only accepts a local pty agent identity",
      json,
    );
  }
  if (
    typeof agent.id !== "string" ||
    !/^agent-[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(agent.id) ||
    reg.agents.filter((candidate) => candidate?.id === agent.id).length !== 1
  ) {
    failWhoami(
      "dure_whoami_strict_agent_id_invalid",
      "strict whoami requires one unique canonical stable agent ID",
      json,
    );
  }
  return agent;
}

function cmdWhoami(reg, opts) {
  const strict = opts.strictSession !== undefined;
  const { agent, source } = strict
    ? { agent: resolveStrictSessionIdentity(reg, opts.strictSession, opts.json), source: "strict_session" }
    : resolveSelf(reg, opts);
  const displayName = agentDisplayName(agent);
  if (opts.json) {
    process.stdout.write(
      JSON.stringify(
        {
          id: agent.id ?? null,
          displayName,
          name: agent.name,
          project: agent.project,
          provider: agent.provider,
          sessionId: agent.sessionId,
          worktree: agent.worktree,
          branch: agent.branch,
          source,
          ...(strict ? { kind: agent.kind } : {}),
        },
        null,
        2,
      ) + "\n",
    );
    return;
  }
  process.stdout.write(displayName + "\n");
}

function pad(s, n) {
  s = s ?? "";
  return s.length >= n ? s.slice(0, n) : s + " ".repeat(n - s.length);
}

// A blank screen is a successful read, but empty output alone cannot be told
// apart from an unreadable session. Hmux names the blank screen's geometry;
// keep a generic note for readers that do not (older Hmux, backend reads).
const BLANK_SCREEN_NOTICE = "screen is blank: the session's terminal shows no text";

function screenRead({ text, notice }, json) {
  const blank = !json && text.trim() === "";
  return {
    text: blank ? "" : text,
    notice: notice || (blank ? BLANK_SCREEN_NOTICE : ""),
  };
}

function writeScreenRead({ text, notice }) {
  if (text) process.stdout.write(text.endsWith("\n") ? text : `${text}\n`);
  if (notice) process.stderr.write(`${notice}\n`);
}

/** The backend that owns a `dure send` target: an SSH Agent's host, or the
 * local backend for a local Agent or an exact local Session. */
function sendTargetBackend(agent) {
  const binding = typeof agent === "string" ? null : agent.runtimeBinding;
  return backendProfileQueryContext({ backendSpecified: true, backend: binding?.source === "ssh" ? binding.hostId : "local" });
}

/** The Session the backend now binds to a registry Agent, when the app's
 * registry still lists an earlier one (see agent-current-session.mjs). */
async function findAgentSessionSuccessor(agent) {
  const { currentAgentSessionSuccessor } = await import("./lib/agent-current-session.mjs");
  return currentAgentSessionSuccessor({
    agent,
    resolveBackend: () =>
      backendProfileQueryContext(
        typeof agent.runtimeBinding?.backendProfileId === "string"
          ? { backendSpecified: true, backend: agent.runtimeBinding.backendProfileId }
          : {},
      ),
  });
}

async function cmdRead(query, opts) {
  if (opts.json && opts.follow) fail("--json cannot be combined with --follow. Request a one-shot JSON snapshot instead.");
  const backendRequested =
    opts.backendSpecified || Boolean(process.env.DURE_BACKEND_PROFILE?.trim());
  let readScreen;
  let readLabel;
  if (backendRequested) {
    const sessionId = query;
    if (!sessionId || !opts.workspace) {
      fail(
        "Usage: dure read <session-id> --workspace <workspace-id> --backend <id> [-f | --json] [-n N]",
      );
    }
    const { collectSessionRead, formatSessionRead, sessionReadExitCode } =
      await import("./lib/session-read.mjs");
    const backend = await backendProfileQueryContext(opts);
    readLabel = sessionId;
    readScreen = async (signal) => {
      const report = await collectSessionRead({
        backend,
        deadlineMs:
          opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
        lines: Math.min(512, Math.max(1, opts.lines || 20)),
        sessionId,
        signal,
        workspaceId: opts.workspace,
      });
      if (opts.json) {
        process.exitCode = sessionReadExitCode(report);
        return { text: JSON.stringify(report), notice: "" };
      }
      if (sessionReadExitCode(report) !== 0) {
        throw new SessionCaptureError("failed", formatSessionRead(report));
      }
      return { text: formatSessionRead(report), notice: "" };
    };
  } else {
    const reg = loadRegistryOptional() ?? { agents: [] };
    const target = resolveReadTarget(reg, query);
    readLabel = target;
    const { agentScreenReader } = await import("./lib/agent-current-session.mjs");
    readScreen = agentScreenReader({
      agent: target,
      capture: (session, signal) =>
        session === target
          ? capture(reg, target, opts.lines, signal, opts)
          : capture(reg, session.sessionId, opts.lines, signal, {
              ...opts,
              workspace: session.workspaceId,
            }),
      findSuccessor: findAgentSessionSuccessor,
      onSuccessor: (session) => {
        readLabel = session.sessionId;
        process.stderr.write(
          `${agentDisplayName(target)} now runs in Session ${session.sessionId} ` +
            `(workspace ${session.workspaceId}); the app's agent registry still lists ` +
            `${target.sessionId}. Reading the current Session.\n`,
        );
      },
    });
  }
  const interruption = captureInterruption();
  if (!opts.follow) {
    try {
      writeScreenRead(screenRead(await readScreen(interruption.signal), opts.json));
    } catch (error) {
      if (error?.kind === "aborted") {
        process.exitCode = 130;
        return;
      }
      fail(error instanceof Error ? error.message : String(error));
    } finally {
      interruption.dispose();
    }
    return;
  }
  // --follow: 주기적으로 캡처해 화면이 바뀌면 다시 그림
  let prev = "";
  let reportedDelay = false;
  try {
    while (!interruption.interrupted()) {
      let out;
      try {
        const { text, notice } = screenRead(await readScreen(interruption.signal), false);
        out = notice ? `${text}\x1b[90m[${notice}]\x1b[0m\n` : text;
        reportedDelay = false;
      } catch (error) {
        if (error?.kind === "aborted") break;
        if (error?.kind === "timeout") {
          if (!reportedDelay) {
            process.stderr.write(
              `\x1b[90m[${error.message}; retrying]\x1b[0m\n`,
            );
            reportedDelay = true;
          }
          await delay(700, interruption.signal);
          continue;
        }
        process.stdout.write("\n\x1b[90m[session ended]\x1b[0m\n");
        return;
      }
      if (out !== prev) {
        prev = out;
        process.stdout.write("\x1b[2J\x1b[H"); // clear
        const label =
          typeof readLabel === "string"
            ? readLabel
            : `${readLabel.name} · ${readLabel.project}`;
        process.stdout.write(
          `\x1b[90m─ ${label} (follow, Ctrl-C to stop) ─\x1b[0m\n`,
        );
        process.stdout.write(out);
      }
      await delay(700, interruption.signal);
    }
  } finally {
    interruption.dispose();
  }
  if (interruption.interrupted()) process.stdout.write("\n");
}

function matchingTranscriptAgents(reg, query, workspaceId = undefined) {
  const matches = matchingAgents(reg, query);
  for (const agent of Array.isArray(reg?.agents) ? reg.agents : []) {
    if (agent?.id === query && !matches.includes(agent)) matches.push(agent);
  }
  if (workspaceId !== undefined) {
    return matches.filter((agent) => {
      const binding = agent.runtimeBinding;
      return binding?.workspaceId === workspaceId;
    });
  }
  return matches;
}

async function writeNativeTranscript(agent, opts) {
  if (opts.backendSpecified) {
    fail("--backend does not apply to a local native CLI transcript.");
  }
  const {
    agentTranscriptFromProvider,
    formatAgentTranscript,
    nativeAgentTranscriptSource,
  } = await import("./lib/agent-transcript.mjs");
  const source = nativeAgentTranscriptSource(agent);
  if (source.kind === "unsupported") {
    fail(
      `Native transcript export is not supported for provider '${agent.provider}'.`,
    );
  }
  if (source.kind === "remote") {
    fail("Native transcript export is not yet available for remote SSH Agents.");
  }
  if (source.kind === "identity_unavailable") {
    fail(
      "The Agent has no exact provider conversation ID yet. Wait for the conversation identity to be observed and try again.",
    );
  }
  const descriptor = loadServer();
  if (
    !Array.isArray(descriptor?.capabilities) ||
    !descriptor.capabilities.includes(PROVIDER_TRANSCRIPT_APP_CAPABILITY)
  ) {
    fail(
      "The running Dure app cannot export native transcripts. Restart it on a build that supports provider_transcript.read_v1.",
    );
  }
  try {
    const response = await requestAppControlRequest({
      descriptor,
      path: "/transcript",
      body: {
        provider: source.provider,
        conversationId: source.conversationId,
      },
      maxResponseBytes: PROVIDER_TRANSCRIPT_RESPONSE_BYTES,
    });
    const transcript = agentTranscriptFromProvider({
      source,
      entryLimit: opts.all ? null : opts.lines || 20,
      transcript: response.transcript,
    });
    process.stdout.write(formatAgentTranscript(transcript, { json: opts.json }));
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }
}

async function cmdTranscript(query, opts) {
  if (
    !query ||
    opts.rest.length !== 1 ||
    opts.follow ||
    (opts.all && opts.linesSpecified) ||
    (opts.linesSpecified && (!Number.isSafeInteger(opts.lines) || opts.lines < 1))
  ) {
    fail(
      "Usage: dure transcript <agent-or-id> [-n N | --all] [--workspace ID] [--backend ID] [--json]",
    );
  }
  const registry = loadRegistryOptional() ?? { agents: [] };
  const matches = matchingTranscriptAgents(registry, query, opts.workspace);
  if (matches.length === 0 && opts.workspace) {
    const allMatches = matchingTranscriptAgents(registry, query);
    if (allMatches.length > 0) {
      fail(
        `No agent '${query}' found in workspace '${opts.workspace}'.\n` +
          `Found ${allMatches.length} agent(s) with that name in other workspaces:\n` +
          allMatches
            .map(
              (agent) => {
                const workspace = agent.runtimeBinding?.workspaceId;
                const workspaceInfo = workspace ? ` workspace=${workspace}` : "";
                return `  ${agent.project}/${agentDisplayName(agent)} (${agent.id}${workspaceInfo})`;
              },
            )
            .join("\n"),
      );
    }
  }
  if (matches.length > 1) {
    fail(
      `'${query}' matches multiple Agents; use project/name, an Agent ID, or --workspace ID:\n` +
        matches
          .map(
            (agent) => {
              const workspace = agent.runtimeBinding?.workspaceId;
              const workspaceInfo = workspace ? ` workspace=${workspace}` : "";
              return `  ${agent.project}/${agentDisplayName(agent)} (${agent.id}${workspaceInfo})`;
            },
          )
          .join("\n"),
    );
  }
  const agent = matches[0];
  const profile =
    agent?.interactionProfile?.kind === "structured_protocol"
      ? agent.interactionProfile
      : undefined;
  if (agent && !profile) {
    await writeNativeTranscript(agent, opts);
    return;
  }
  if (
    profile &&
    opts.backendSpecified &&
    opts.backend !== profile.backendProfileId
  ) {
    fail(
      `This Agent belongs to backend profile '${profile.backendProfileId}', not '${opts.backend}'.`,
    );
  }
  const backend = await backendProfileQueryContext(
    profile
      ? {
          ...opts,
          backendSpecified: true,
          backend: profile.backendProfileId,
        }
      : opts,
  );
  const interruption = captureInterruption();
  try {
    const {
      collectBackendAgentTranscript,
      formatBackendAgentTranscript,
    } = await import("./lib/agent-transcript-command.mjs");
    const transcript = await collectBackendAgentTranscript({
      agentId: agent?.id ?? query,
      backend,
      deadlineMs:
        opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
      entryLimit: opts.all ? null : opts.lines || 20,
      expectedInteractionSessionId: profile?.interactionSessionId,
      signal: interruption.signal,
    });
    process.stdout.write(
      formatBackendAgentTranscript(transcript, { json: opts.json }),
    );
  } catch (error) {
    if (interruption.interrupted()) {
      process.exitCode = 130;
      return;
    }
    fail(error instanceof Error ? error.message : String(error));
  } finally {
    interruption.dispose();
  }
}

async function cmdLogs(reg, agent, lines) {
  const interruption = captureInterruption();
  try {
    writeScreenRead(screenRead(await capture(reg, agent, lines, interruption.signal), false));
  } catch (error) {
    if (error?.kind === "aborted") {
      process.exitCode = 130;
      return;
    }
    fail(error instanceof Error ? error.message : String(error));
  } finally {
    interruption.dispose();
  }
}

function loadServer() {
  return loadAppControlDescriptor(APP_CONTROL_DIR);
}

async function requestAppControl(path, body = {}) {
  try {
    return await requestAppControlRequest({
      descriptor: loadServer(),
      path,
      body,
    });
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }
}

async function cmdClient(args) {
  const request = clientPresentationRequestedCommand(args);
  const json = clientPresentationJsonRequested(args);
  try {
    const report = await runClientPresentationCommand(args, {
      descriptor: loadServer(),
      directory: APP_CONTROL_DIR,
      collectSpace: (spaceId) => collectSpaceReport("show", spaceId),
    });
    if (report.help) {
      process.stdout.write(`${CLIENT_PRESENTATION_HELP}\n`);
      return;
    }
    process.stdout.write(
      json
        ? `${JSON.stringify(report)}\n`
        : `${formatClientPresentationReceipt(report)}\n`,
    );
    process.exitCode = clientPresentationExitCode(report);
  } catch (error) {
    const report = clientPresentationErrorReport(error, request);
    if (json) process.stderr.write(`${JSON.stringify(report)}\n`);
    else {
      process.stderr.write(
        `\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`,
      );
      if (report.error.nextAction) {
        process.stderr.write(`  → ${report.error.nextAction}\n`);
      }
    }
    process.exitCode = 2;
  }
}

function sessionQueryClientId() {
  const configured = process.env.DURE_CLIENT_ID?.trim();
  if (
    configured &&
    !/^[A-Za-z0-9](?:[A-Za-z0-9._:-]{0,126}[A-Za-z0-9])?$/.test(configured)
  ) {
    fail("DURE_CLIENT_ID has an invalid format.");
  }
  return configured ? `client:${configured}` : `app-channel:${APP_CHANNEL}`;
}

async function backendProfileQueryContext(opts) {
  try {
    const { selectBackendProfileForRequest } = await import(
      "./lib/local-backend.mjs"
    );
    const { resolveBackendSshReferencesFromEnvironment } = await import(
      "./lib/backend-ssh-references.mjs"
    );
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: CLI_SCRIPT_PATH,
      explicitId: opts.backendSpecified ? opts.backend : undefined,
    });
    return {
      profile: selection.profile,
      transportOptions: {
        resolveSshReferences: (references) =>
          resolveBackendSshReferencesFromEnvironment(references),
      },
    };
  } catch (error) {
    return { error };
  }
}

async function sessionQueryContext(opts, loadSessionClientProjection) {
  const registry = loadSessionClientProjection({
    registryPath: REG,
    clientId: sessionQueryClientId(),
  });
  const backendRequested = !opts.allBackends &&
    (opts.backendSpecified || Boolean(process.env.DURE_BACKEND_PROFILE?.trim()));
  return {
    registry,
    backend: backendRequested ? await backendProfileQueryContext(opts) : null,
  };
}

async function emitSessionQuery(action, sessionId, opts) {
  const {
    collectAliveSessionQuery,
    collectSessionQuery,
    formatSessionQuery,
    loadSessionClientProjection,
    sessionQueryExitCode,
    withRecoveryWaits,
  } = await import("./lib/session-query.mjs");
  const { registry, backend } = await sessionQueryContext(
    opts,
    loadSessionClientProjection,
  );
  // A Hmux listing of this machine reads the managed local backend's waits
  // as its catalog records it, so listing still never starts a service.
  const { recordedManagedLocalProfile } = await import("./lib/local-backend.mjs");
  const localProfile = backend ? null : recordedManagedLocalProfile();
  const query = {
    action,
    hmuxCommand: hmuxCommand(),
    sessionId,
    workspaceId: opts.workspace,
    cursor: opts.cursor,
    registry,
    deadlineMs:
      opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
    probeBudgetMs:
      opts.probeBudgetMs === undefined ? undefined : Number(opts.probeBudgetMs),
    backend,
  };
  // --alive (only alive sessions) filters every page of the census; each
  // backend's recovery waits are read once for its whole listing.
  const collect = withRecoveryWaits(
    action === "list" && opts.alive ? collectAliveSessionQuery : collectSessionQuery,
    { localBackend: localProfile && { profile: localProfile, transportOptions: {} } },
  );
  const allBackends = opts.allBackends
    ? await import("./lib/session-query-all-backends.mjs")
    : null;
  const report = allBackends
    ? await allBackends.collectAllBackendsSessionQuery({
        query,
        collect,
        resolveBackend: (backend) =>
          backendProfileQueryContext({ backendSpecified: true, backend }),
      })
    : await collect(query);

  // Apply client-side filtering for ls command
  if (action === "list" && report.kind === "dure.sessions.list") {
    let filtered = report.sessions;

    // Filter by --hide-provider (can be repeated)
    if (opts.hideProvider && opts.hideProvider.length > 0) {
      const hiddenProviders = Array.isArray(opts.hideProvider) ? opts.hideProvider : [opts.hideProvider];
      filtered = filtered.filter((session) => !hiddenProviders.includes(session.provider.id));
    }

    report.sessions = filtered;
  }

  const text = report.backends
    ? allBackends.formatAllBackendsSessionQuery(report)
    : formatSessionQuery(report);
  process.stdout.write((opts.json ? JSON.stringify(report) : text) + "\n");
  process.exitCode = sessionQueryExitCode(report);
}

const LS_USAGE =
  "dure ls [--cursor start|CURSOR] [--backend ID | --all-backends] [--json] [--deadline-ms N] [--probe-budget-ms N] [--alive] [--hide-provider ID...]";

async function cmdLs(opts) {
  if (
    opts.rest.length !== 0 ||
    opts.workspace !== undefined ||
    (opts.allBackends && (opts.backendSpecified || opts.cursor !== undefined))
  ) {
    fail(`Usage: ${LS_USAGE}`);
  }
  return emitSessionQuery("list", undefined, opts);
}

const SESSION_QUERY_HELP = `Usage: ${LS_USAGE}
       dure sessions list [--cursor start|CURSOR] [--backend ID] [--json] [--deadline-ms N] [--probe-budget-ms N]
       dure inspect <session-id> [--workspace ID] [--backend ID] [--json]
       dure sessions show <session-id> [--workspace ID] [--backend ID] [--json]
       dure sessions recent [--json]

List and inspect read canonical backend Sessions without requiring a running app.
inspect accepts a Session ID, not a pane ID. For a pane use:
  dure client pane state <pane-id> --json
  dure client observe --json
Observe includes each pane's session/workspace binding; keep its backend for SSH.
dure spaces show <space-id> joins every pane in a Space to its session liveness.
inspect --json includes conversationId and runtime.conversationIdentity when the
Host has observed them. It does not guess a provider's conversation log path.
IDLE and idleSinceMs say how long, and since when (Unix ms), the Host has seen an
agent waiting at a quiet prompt; runtime.semanticIdleMs is the raw age. IDLE shows
- and idleSinceMs is null while the agent works or needs input or approval, and
when the Host cannot say.
CPU and PROCS, and processLoad ({cpuPercent, processCount, windowMs}), say how
much the Session's provider process tree used over the Host's last few seconds:
percent of one CPU, so two busy cores read 200%, and its live processes,
including sub-agents, shells and test runs. Sessions of every project on the
backend are listed; add --all-backends for the other backends. They show - and
processLoad is null until the Host has measured once, for exited Sessions, and
for Hosts that predate the fact.
ACTIVITY shows error:usage_limit, error:rate_limit or error:provider_error, and
runtime.agentRuntimeState.turnFailure the same reason, when the agent's last
turn failed and its provider said why. Claude reports its 5-hour, weekly and
per-model limits as rate_limit. The reason stays until another turn starts: the
provider does not retry, a reset alone does not wake the agent, and a message
sent before the reset starts a turn that stops the same way. Hosts that predate
the reason show error.
HELD and heldPrompts ({count, sinceMs}) say how many messages, such as inbox
wakes, the Host refused because unsent text stands at the agent's prompt, and
since when. They wait until that text is sent or cleared in the terminal; Dure
never sends it. HELD shows - and heldPrompts is null when none are held, and
for Hosts that predate the fact.
CONTINUES and recoveryWaits ([{agentId, attemptId, resumeAtMs}]) say when the
backend's recovery continues the row's Agents by itself after the usage limit
that stopped them resets (see dure recovery --help), read from the backend
that owns the row; plain dure ls asks this machine's backend only when it
already runs. CONTINUES shows - and recoveryWaits is [] when none of them
waits; CONTINUES shows unknown and recoveryWaits is null when that backend
cannot say.
For durable Runs after restart, including headless Runs, use dure runs list.
Use --cursor start for the first ordered page, then pagination.nextCursor until null.
Pages are live observations ordered by workspace/session ID, not a frozen snapshot.
complete means the census succeeded; inventoryComplete means no more rows remain
after this page, and observationComplete means every returned row was probed.
Recent lists provider history through the connected app. It is not a liveness
check; use dure ls --alive for live sessions. With --json, a failure prints one
{kind: "dure.sessions.recent.error", error: {code, message, nextAction}} object
on stderr.

Filtering options (dure ls only):
  --alive                   Show only alive sessions from every census page (exclude exited and unknown)
  --hide-provider ID        Hide sessions from the specified provider ID (can be repeated)
  --all-backends            List every configured backend profile in one table with a
                            BACKEND column; --json adds backendProfileId to each row
                            and a backends array with each backend's status. A backend
                            that cannot be reached is reported with its error and does
                            not hide the others. --deadline-ms applies to each backend.
                            Exits 2 only when no backend answered. To page one backend,
                            use --backend ID with --cursor. Not with --backend or --cursor.

Use --help or -h to show this help without contacting a backend.
`;

async function cmdSessions(sub, opts) {
  if (opts.allBackends) fail("--all-backends is only supported by dure ls.");
  if (sub === undefined || sub === "recent") {
    if (opts.rest.length !== (sub === undefined ? 0 : 1)) {
      fail("Usage: dure sessions recent [--json]");
    }
    const {
      collectRecentSessions,
      formatRecentSessionsError,
      recentSessionsErrorReport,
    } = await import("./lib/sessions-recent-command.mjs");
    let sessions;
    try {
      sessions = await collectRecentSessions({ descriptor: loadServer() });
    } catch (error) {
      const report = recentSessionsErrorReport(error);
      process.stderr.write(
        opts.json
          ? `${JSON.stringify(report)}\n`
          : `${formatRecentSessionsError(report, { color: process.stderr.isTTY })}\n`,
      );
      process.exitCode = 1;
      return;
    }
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(sessions)}\n`);
      return;
    }
    for (const session of sessions) {
      process.stdout.write(
        `${session.provider}\t${session.id}\t${session.cwd}\t${session.title}\n`,
      );
    }
    return;
  }
  const action = sub;
  const sessionId = opts.rest[1];
  if (
    !["list", "show"].includes(action) ||
    (action === "list" && (opts.rest.length !== 1 || opts.workspace !== undefined)) ||
    (action === "show" && (opts.rest.length !== 2 || !sessionId))
  ) {
    fail(
      "Usage: dure sessions list [--backend ID] [--json] [--deadline-ms N] [--probe-budget-ms N]\n" +
        "        dure sessions show <session-id> [--backend ID] [--workspace ID] [--json]",
    );
  }
  return emitSessionQuery(action, sessionId, opts);
}

const PROJECTS_HELP = `Usage: dure projects list [--backend ID] [--json] [--verbose] [--deadline-ms N]
       dure projects show <project-id> [--backend ID] [--json] [--verbose] [--deadline-ms N]
       dure projects register <project-id> [--path PATH] [--name NAME] [--backend ID] [--json] [--verbose] [--deadline-ms N]

Register a directory explicitly in the selected backend's project catalog.
Registration creates no Run, pane or worktree. It is separate from client project add.
<project-id> is a stable ID: 1-64 lowercase letters, digits, dots, underscores or
hyphens, starting and ending with a letter or digit.

  --path PATH       Directory to register; defaults to the current directory.
                    Local paths are resolved from the current directory.
                    For SSH, use an absolute path on the selected backend.
  --name NAME       Display name; defaults to <project-id>.
  --backend ID      Select the backend (otherwise DURE_BACKEND_PROFILE or default).
  --json            Print a structured result. source.backend carries the backend
                    identity, protocol and capabilityCount.
  --verbose         Also include the backend's full capabilities list in source.backend.
  --deadline-ms N   Request deadline, 1-10000 ms (default 2500).
  --help, -h        Print this help without contacting a backend.

dure run --path PATH selects the registered project containing that directory.
Without --project or --path, Run uses the current directory as its selector.
Keep the same backend selection when registering and running a project.
`;

async function cmdProjects(sub, opts) {
  const action = sub;
  const projectId = opts.rest[1];
  const registering = action === "register";
  if (
    !["list", "register", "show"].includes(action) ||
    (action === "list" && opts.rest.length !== 1) ||
    (["register", "show"].includes(action) &&
      (opts.rest.length !== 2 || !projectId)) ||
    (registering &&
      ((opts.pathSpecified && !opts.path) ||
        (opts.nameSpecified && !opts.name))) ||
    (!registering && (opts.pathSpecified || opts.nameSpecified))
  ) {
    fail(PROJECTS_HELP);
  }
  const {
    collectProjectCommand,
    formatProjectCommand,
    projectCommandExitCode,
  } = await import("./lib/project-client.mjs");
  const backend = await backendProfileQueryContext(opts);
  const report = await collectProjectCommand({
    action,
    projectId,
    projectPath: registering
      ? backendProjectPathSelector(opts, backend, true)
      : undefined,
    displayName: registering ? opts.name || projectId : undefined,
    backend,
    deadlineMs:
      opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
    verbose: opts.verbose === true,
  });
  process.stdout.write(
    (opts.json ? JSON.stringify(report) : formatProjectCommand(report)) + "\n",
  );
  process.exitCode = projectCommandExitCode(report);
}

async function cmdProviderLaunchDefaults(sub, opts) {
  const action = sub;
  const providerId = opts.rest[1];
  const permissionMode = opts.rest[2];
  if (
    !["get", "set"].includes(action) ||
    (action === "get" && opts.rest.length !== 1) ||
    (action === "set" &&
      (opts.rest.length !== 3 ||
        !providerId ||
        !["require_approvals", "bypass_approvals"].includes(
          permissionMode,
        )))
  ) {
    fail(
      "Usage: dure provider-defaults get [--backend ID] [--json]\n" +
        "        dure provider-defaults set <provider-id> require_approvals|bypass_approvals [--idempotency-key KEY] [--backend ID] [--json]",
    );
  }
  const {
    collectProviderLaunchDefaults,
    formatProviderLaunchDefaults,
    providerLaunchDefaultsExitCode,
  } = await import("./lib/provider-launch-defaults.mjs");
  const backend = await backendProfileQueryContext(opts);
  const report = await collectProviderLaunchDefaults({
    action,
    providerId,
    permissionMode,
    idempotencyKey:
      action === "set"
        ? opts.idempotencyKey ||
          `provider-defaults:${randomUUID().replaceAll("-", "")}`
        : undefined,
    backend,
  });
  process.stdout.write(
    `${opts.json ? JSON.stringify(report) : formatProviderLaunchDefaults(report)}\n`,
  );
  process.exitCode = providerLaunchDefaultsExitCode(report);
}

async function cmdAgentSpawn(sub, opts) {
  const action = sub;
  const operationId = opts.operationId;
  const idempotencyKey = opts.idempotencyKey;
  // --worktree NAME selects the same dedicated checkout `dure run` does.
  const namedWorktree =
    typeof opts.worktree === "string" ? opts.worktree : undefined;
  const dedicatedWorktree =
    namedWorktree !== undefined
      ? {
          kind: "dedicated",
          ...(opts.baseCommit ? { base_commit_sha: opts.baseCommit } : {}),
          branch: opts.branch || `agent/${namedWorktree}`,
        }
      : !opts.worktreeSpecified && opts.baseCommit && opts.branch
        ? {
            kind: "dedicated",
            base_commit_sha: opts.baseCommit,
            branch: opts.branch,
          }
        : opts.worktree === false
          ? { kind: "project_root" }
          : null;
  const invalidPreview =
    action === "preview" &&
    ((Boolean(opts.project) ? 1 : 0) + (opts.pathSpecified ? 1 : 0) !== 1 ||
      (opts.pathSpecified && !opts.path) ||
      !opts.provider ||
      !opts.name ||
      !idempotencyKey ||
      !dedicatedWorktree ||
      (namedWorktree !== undefined &&
        !/^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/.test(namedWorktree)) ||
      (opts.baseCommit !== undefined && !opts.baseCommit) ||
      (opts.branch !== undefined && !opts.branch) ||
      (opts.account !== undefined && !opts.account) ||
      (opts.setupCommand !== undefined &&
        (!opts.setupCommand || dedicatedWorktree?.kind !== "dedicated")) ||
      (opts.skipPermissions === true && opts.permissionOverride !== undefined) ||
      (opts.permissionOverride !== undefined &&
        !["require_approvals", "auto_edit", "bypass_approvals"].includes(
          opts.permissionOverride,
        )) ||
      invalidRunParentOptions(opts) ||
      operationId !== undefined ||
      (opts.worktree === false &&
        (opts.baseCommit !== undefined || opts.branch !== undefined)));
  const invalidStatus =
    action === "status" &&
    (((operationId === undefined) === (idempotencyKey === undefined)) ||
      opts.project !== "" ||
      opts.pathSpecified === true ||
      opts.provider !== undefined ||
      opts.name !== "" ||
      opts.prompt !== "" ||
      opts.worktreeSpecified === true ||
      opts.baseCommit !== undefined ||
      opts.branch !== undefined ||
      opts.setupCommand !== undefined ||
      opts.skipPermissions === true ||
      opts.permissionOverride !== undefined ||
      opts.account !== undefined ||
      hasRunParentOptions(opts));
  const invalidApply =
    action === "apply" &&
    (!operationId ||
      !opts.planToken ||
      !opts.expectedSequence ||
      idempotencyKey !== undefined ||
      opts.project !== "" ||
      opts.pathSpecified === true ||
      opts.provider !== undefined ||
      opts.name !== "" ||
      opts.worktreeSpecified === true ||
      opts.baseCommit !== undefined ||
      opts.branch !== undefined ||
      opts.setupCommand !== undefined ||
      opts.skipPermissions === true ||
      opts.permissionOverride !== undefined ||
      opts.account !== undefined ||
      hasRunParentOptions(opts));
  if (
    !["preview", "apply", "status"].includes(action) ||
    opts.rest.length !== 1 ||
    // A send delivery pins a terminal session, which only dure run chooses.
    opts.sendDelivery !== undefined ||
    invalidPreview ||
    invalidApply ||
    invalidStatus
  ) {
    fail(
      "Usage: dure spawn preview (--project ID | --path PATH) --provider ID --name NAME --idempotency-key KEY " +
        "(--no-worktree | --worktree NAME [--base-commit SHA] [--branch REF] | --base-commit SHA --branch REF) [--account ACCOUNT_ID|default] [--setup-command COMMAND] [--prompt TEXT] [--permission-override require_approvals|auto_edit|bypass_approvals] [--skip-permissions] [--parent AGENT | --parent SESSION_ID --parent-workspace ID | --no-parent] [--backend ID] [--json] [--verbose]\n" +
        "        dure spawn apply --operation-id ID --plan-token TOKEN --expected-sequence N [--prompt TEXT] [--backend ID] [--json] [--verbose]\n" +
        "        dure spawn status (--operation-id ID | --idempotency-key KEY) [--backend ID] [--json] [--verbose]",
    );
  }
  const {
    agentSpawnQueryExitCode,
    collectAgentSpawnQuery,
    formatAgentSpawnQuery,
  } = await import("./lib/agent-spawn-query.mjs");
  const backend = await backendProfileQueryContext(opts);
  // A preview records the same parent `dure run` would.
  let runParent = { parent: undefined };
  if (action === "preview") {
    const { loadSessionClientProjection } = await import("./lib/session-query.mjs");
    runParent = await resolveCliRunParent(
      opts,
      backend,
      loadSessionClientProjection({ registryPath: REG, clientId: sessionQueryClientId() }),
      "dure.agent_spawn.error",
    );
  }
  if (!runParent) return;
  // --account binds the plan to the same execution profile `dure run` would.
  let executionProfile;
  if (opts.account !== undefined) {
    const { resolveAgentRunAccount } = await import("./lib/agent-run.mjs");
    try {
      executionProfile = await resolveAgentRunAccount({
        descriptor: loadServer(),
        providerId: opts.provider,
        backendProfileId: backend.profile?.id ?? "local",
        account: opts.account,
        backend,
      });
    } catch (error) {
      writeCliActionError(
        error,
        opts,
        "dure.agent-spawn/v1",
        "dure.agent_spawn.error",
        "agent_launch_account_unavailable",
      );
      return;
    }
  }
  const report = await collectAgentSpawnQuery({
    action,
    projectId: opts.project || undefined,
    projectPath: backendProjectPathSelector(opts, backend),
    providerId: opts.provider,
    agentName: opts.name,
    worktree: dedicatedWorktree,
    executionProfile,
    permissionOverride: opts.skipPermissions
      ? "bypass_approvals"
      : opts.permissionOverride,
    setupCommand: opts.setupCommand,
    parent: runParent.parent,
    prompt: opts.prompt || undefined,
    operationId,
    planToken: opts.planToken,
    expectedLastSequence:
      opts.expectedSequence === undefined
        ? undefined
        : Number(opts.expectedSequence),
    idempotencyKey,
    backend,
    deadlineMs:
      opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
    verbose: opts.verbose === true,
  });
  writeAgentSpawnReport(report, opts, {
    agentSpawnQueryExitCode,
    formatAgentSpawnQuery,
  });
}

function backendProjectPathSelector(opts, backend, defaultToCwd = false) {
  if (!opts.pathSpecified && !defaultToCwd) return undefined;
  const path = opts.pathSpecified ? opts.path : process.cwd();
  return backend.profile?.transport.kind === "ssh" ? path : resolvePath(path);
}

function writeAgentSpawnReport(report, opts, formatters) {
  process.stdout.write(
    (opts.json
      ? JSON.stringify(report)
      : formatters.formatAgentSpawnQuery(report)) + "\n",
  );
  process.exitCode = formatters.agentSpawnQueryExitCode(report);
}

const RUN_HELP = `dure run — backend-owned Run + optional connected-client pane

Usage:
  dure run [--project ID | --path PATH] [--provider ID] [--name NAME]
           [--worktree NAME [--base-commit SHA] [--branch REF]]
           [--setup-command COMMAND] [--account ACCOUNT_ID|default]
           [--runtime chat|terminal] [--send-delivery inbox]
           [--permission-override require_approvals|auto_edit|bypass_approvals]
           [--skip-permissions]
           [--space ID|NAME] [--idempotency-key KEY] [--backend ID] [--json] [--verbose]
           [--lead [--merge-policy auto|review]]
           [--parent AGENT | --parent SESSION_ID --parent-workspace ID | --no-parent]
           [--notify all|attention|none] <prompt>
  dure spawn [run options] [prompt]
  dure spawn --reuse --project ID|NAME --name AGENT
             [--agent PROVIDER | --provider PROVIDER]
             [--prompt TEXT] [--window-label LABEL]
             [--idempotency-key KEY] [--json]

--project selects a registered backend project by ID. --path selects the registered
project containing the directory; it does not register a project or change its root.
Without either selector, the current directory selects the containing project.
Local paths resolve from the current directory; SSH paths must be absolute on that host.
Register explicitly with dure projects register <project-id> --path PATH first,
keeping the same --backend selection. Use dure projects register --help for flags.
--worktree NAME starts a new branch in its own checkout: agent/NAME, or the name --branch gives.
A branch that already exists is refused before anything starts.
When --space is omitted inside an exact Hmux pane, the new pane opens in the same Space.
In a terminal or CI environment without a verified calling pane, the Run executes headlessly.
A pane follows the connected app's Default agent pane setting. A headless Run uses the provider's
chat runtime when the host has one (read it with dure transcript AGENT_ID) and a terminal session
otherwise. A local Run the connected app adopts stays a terminal session. When that default is a
terminal session but the execution host has no Dure-managed terminal integration for the provider,
the Run starts in the provider's chat runtime instead and says so on stderr.
--runtime chat|terminal chooses the interface wherever the command runs, overriding those defaults.
chat stops before anything starts when the host has no chat runtime for the provider (it cannot
be combined with --setup-command); terminal never falls back to chat.
--send-delivery inbox makes the agent's durable inbox the only way dure send reaches it: every
dure send to it becomes a tracked message, options that only terminal input has are refused,
and nothing falls back to terminal input. The Run records the choice, and neither the agent nor a
prompt can change it; the person keeps typing in the terminal. An inbox needs a terminal session,
so it starts one (it cannot be combined with --runtime chat). summary.sendDelivery reports it.
A connected current app supplies its selected provider account, including headless Runs.
--account selects an exact account ID; --account default uses the provider default.
It accepts app account IDs and the IDs registered on the backend, the same IDs
runs switch-account accepts; dure recovery get PROVIDER lists registered IDs.
Without account-selection support, omitted --account uses the provider default.
A registered ID starts the Run even when the app cannot be reached; an omitted
--account then fails before launch, because the app's selected account is unknown.
The Run receipt executionProfile identifies the credential reference and generation.
With --json the receipt starts with summary: agentId, sessionId, workspaceId, panelId,
spaceId, state (the Run receipt state), presentation (the pane outcome),
interactionProfile, parent, parentAgent, sendDelivery, startupGate (login or workspace_trust when the provider is
stopped at sign-in or at its folder-trust prompt) and error (stage, code and detail of the
failure when the Run stopped short); a value the receipt cannot vouch for is null. The full receipt,
presentation and registration follow unchanged. source.backend carries the backend
identity, protocol and capabilityCount; --verbose adds its full capabilities list.
Exit 0 the Run succeeded; 1 its receipt did not succeed; 2 the backend or request failed
before a receipt confirmed a Run (retry with the same --idempotency-key, which resumes
that one plan); 3 the Run succeeded but its pane did not open. On 3 the agent keeps
working headlessly: do not start it again; reopen a pane with dure runs open AGENT_ID --space ID.
--lead starts a lead Run: the prompt is the goal, and the CLI prepends the bundled lead
brief, which sends the agent to dure skills get dure-lead — split the goal into tracked
issues, start one worker Run per item in its own worktree, watch them, merge what passes
and report. Only the prompt changes; no other state is created. spawn rejects --lead.
--merge-policy sets how worker pull requests merge: auto (default) lets each worker merge
its own green pull request; review holds every one for a person's approval (a GitHub
approval, or the lead:approved label on the pull request) before the lead merges it, and
puts that rule in every worker brief from the first dispatch. It requires --lead.
Run from inside an agent's terminal pane on the local backend, the new Run records that
agent's exact Session as its parent (summary.parent in --json); run from a Chat agent's
tool shell, it records that agent's ID (summary.parentAgent). --no-parent records none.
--parent links another agent on the same backend by name, Agent ID or Session ID through
the app's Agent list; with --parent-workspace it takes an exact Session ID. An explicit
parent the backend can't record is refused before anything starts. The parent waits for
its children with dure wait --children all|any. Each time a child finishes a turn, needs
input or approval, stops on an error, exits or is stopped, the backend also tells the parent
in one short Message: what happened, the pull requests its answer names and the answer's
first paragraph. dure runs response CHILD prints the whole answer. A terminal parent gets it
in its Session's inbox and is woken; a Chat parent gets it as its next input.
--notify chooses which of those reach the parent: all (default), attention (everything but
finished turns) or none. It needs a parent; dure runs notify CHILD MODE changes it later.
The link grants no control over either Run.
spawn --reuse reuses an existing Agent without creating a new provider.`;

/** Whether any of the parent flags a new Run takes is given. */
function hasRunParentOptions(opts) {
  return opts.parent !== undefined || opts.parentWorkspace !== undefined || opts.noParent === true;
}

/** The parent flags `dure run` and `dure spawn preview` share:
 * --parent AGENT, --parent SESSION_ID --parent-workspace ID, or --no-parent. */
function invalidRunParentOptions(opts) {
  return (
    (opts.parent !== undefined && !opts.parent) ||
    (opts.parentWorkspace !== undefined &&
      (!opts.parentWorkspace || opts.parent === undefined)) ||
    (opts.noParent === true && opts.parent !== undefined)
  );
}

/** The parent a new Run records (run-parent.mjs), or null after writing why
 * it can't be resolved. `registry`, the app's Agent list, resolves
 * --parent AGENT. */
async function resolveCliRunParent(opts, backend, registry, errorKind) {
  const { resolveRunParent } = await import("./lib/run-parent.mjs");
  try {
    return resolveRunParent({
      selector: opts.parent,
      workspaceId: opts.parentWorkspace,
      noParent: opts.noParent === true,
      environment: process.env,
      registry,
      backend,
    });
  } catch (error) {
    writeCliActionError(error, opts, "dure.run-parent/v1", errorKind, "run_parent_invalid");
    return null;
  }
}

function writeCliActionError(
  error,
  opts,
  apiVersion,
  kind,
  fallbackCode = "client_action_failed",
) {
  const code = typeof error?.code === "string" ? error.code : fallbackCode;
  const message = error instanceof Error ? error.message : String(error);
  if (opts.json) {
    process.stderr.write(
      `${JSON.stringify({
        schemaVersion: 1,
        apiVersion,
        kind,
        error: { code, message },
      })}\n`,
    );
  } else {
    process.stderr.write(`\x1b[31m${code}: ${message}\x1b[0m\n`);
  }
  process.exitCode = 2;
}

async function cmdLegacySpawnReuse(opts, prompt, positionalPrompt, providerId) {
  if (
    !opts.project ||
    !opts.name ||
    (Boolean(opts.prompt) && Boolean(positionalPrompt)) ||
    (Boolean(opts.agent) && Boolean(opts.provider) && opts.agent !== opts.provider) ||
    opts.pathSpecified === true ||
    opts.worktreeSpecified === true ||
    opts.spaceSpecified === true ||
    opts.spaceId !== undefined ||
    opts.desktopId !== undefined ||
    opts.baseCommit !== undefined ||
    opts.branch !== undefined ||
    opts.operationId !== undefined ||
    opts.planToken !== undefined ||
    opts.expectedSequence !== undefined ||
    opts.skipPermissions === true ||
    opts.permissionOverride !== undefined ||
    opts.setupCommand !== undefined ||
    opts.runtime !== undefined || opts.sendDelivery !== undefined ||
    opts.backendSpecified === true || opts.account !== undefined ||
    opts.mergePolicy !== undefined ||
    hasRunParentOptions(opts)
  ) {
    fail(RUN_HELP);
  }
  const idempotencyKey =
    opts.idempotencyKey ||
    `reuse-${randomUUID().replaceAll("-", "").slice(0, 12)}`;
  if (!opts.idempotencyKey) {
    process.stderr.write(`Retry key: ${idempotencyKey}\n`);
  }
  const { formatAgentReuse, reuseExistingAgent } = await import(
    "./lib/agent-reuse.mjs"
  );
  let report;
  try {
    report = await reuseExistingAgent({
      descriptor: loadServer(),
      project: opts.project,
      provider: providerId,
      name: opts.name,
      prompt,
      idempotencyKey,
      windowLabel: opts.windowLabel,
    });
  } catch (error) {
    writeCliActionError(
      error,
      opts,
      "dure.agent-reuse/v1",
      "dure.agent.reuse.error",
      "agent_reuse_failed",
    );
    return;
  }
  process.stdout.write(
    `${opts.json ? JSON.stringify(report) : formatAgentReuse(report)}\n`,
  );
  process.exitCode = 0;
}

async function cmdRun(opts, { legacySpawn = false } = {}) {
  const positionalPrompt = opts.rest.join(" ");
  const prompt = legacySpawn ? opts.prompt || positionalPrompt : positionalPrompt;
  const legacyOptionStyle =
    legacySpawn && (Boolean(opts.agent) || Boolean(opts.prompt));
  const requestedProviderId = legacySpawn
    ? opts.provider || opts.agent || undefined
    : opts.provider || undefined;
  if (legacySpawn && opts.reuse) {
    return cmdLegacySpawnReuse(
      opts,
      prompt,
      positionalPrompt,
      requestedProviderId,
    );
  }
  const providerId = requestedProviderId || "claude";
  const leadRun =
    opts.lead === true || opts.mergePolicy !== undefined
      ? await import("./lib/lead-run-prompt.mjs")
      : null;
  const { AGENT_SPAWN_SEND_DELIVERIES } = await import("./lib/agent-spawn-query.mjs");
  if (
    (opts.account !== undefined && !opts.account) ||
    (!legacySpawn && !prompt) ||
    (legacySpawn && opts.lead === true) ||
    (opts.mergePolicy !== undefined &&
      (opts.lead !== true ||
        !leadRun.LEAD_MERGE_POLICIES.includes(opts.mergePolicy))) ||
    (!legacySpawn && opts.reuse === true) ||
    (legacySpawn && Boolean(opts.prompt) && Boolean(positionalPrompt)) ||
    (legacySpawn &&
      Boolean(opts.agent) &&
      Boolean(opts.provider) &&
      opts.agent !== opts.provider) ||
    (!legacySpawn && (Boolean(opts.prompt) || Boolean(opts.agent))) ||
    (opts.projectSpecified && !opts.project) ||
    (opts.pathSpecified && !opts.path) ||
    (opts.projectSpecified && opts.pathSpecified) ||
    (opts.spaceSpecified && !opts.space) ||
    (opts.worktreeSpecified && opts.worktree !== false && !opts.worktree) ||
    (typeof opts.worktree === "string" &&
      !/^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/.test(opts.worktree)) ||
    ((opts.baseCommit !== undefined || opts.branch !== undefined) &&
      typeof opts.worktree !== "string") ||
    (opts.setupCommand !== undefined &&
      (!opts.setupCommand || typeof opts.worktree !== "string")) ||
    (opts.runtime !== undefined && !["chat", "terminal"].includes(opts.runtime)) ||
    (opts.runtime === "chat" && opts.setupCommand !== undefined) ||
    (opts.sendDelivery !== undefined &&
      (!AGENT_SPAWN_SEND_DELIVERIES.includes(opts.sendDelivery) || opts.runtime === "chat")) ||
    (opts.baseCommit !== undefined && !opts.baseCommit) ||
    (opts.branch !== undefined && !opts.branch) ||
    opts.spaceId !== undefined ||
    opts.desktopId !== undefined ||
    opts.windowLabel !== undefined ||
    opts.operationId !== undefined ||
    opts.planToken !== undefined ||
    opts.expectedSequence !== undefined ||
    invalidRunParentOptions(opts) ||
    (opts.notify !== undefined && !CHILD_RESULT_NOTIFY_MODES.includes(opts.notify)) ||
    (opts.skipPermissions === true && opts.permissionOverride !== undefined) ||
    (opts.permissionOverride !== undefined &&
      !["require_approvals", "auto_edit", "bypass_approvals"].includes(
        opts.permissionOverride,
      ))
  ) {
    fail(RUN_HELP);
  }
  // --lead: the positional prompt is the goal; the Run carries the bundled
  // lead brief in front of it. Composed here, after validation, so an empty
  // goal is refused by the usage check above like any missing prompt.
  const runPrompt =
    opts.lead === true
      ? leadRun.leadRunPrompt(prompt, { mergePolicy: opts.mergePolicy })
      : prompt || undefined;
  const {
    failedRunPresentation,
    formatRunPresentation,
    hasPresentableAgentRuntime,
    presentAgentRunRuntime,
    registerAgentRunInBackground,
    resolveRunPresentationTarget,
    runCommandExitCode,
    runReceiptSummary,
  } = await import("./lib/run-presentation.mjs");
  const { loadSessionClientProjection } = await import(
    "./lib/session-query.mjs"
  );
  const clientRegistry = loadSessionClientProjection({
    registryPath: REG,
    clientId: sessionQueryClientId(),
  });
  let presentationTarget;
  try {
    presentationTarget = resolveRunPresentationTarget({
      spaceSelector: opts.spaceSpecified ? opts.space : undefined,
      environment: process.env,
      registry: clientRegistry,
    });
  } catch (error) {
    writeCliActionError(
      error,
      opts,
      "dure.run-presentation/v1",
      "dure.run.error",
      "client_presentation_failed",
    );
    return;
  }
  const idempotencyKey =
    opts.idempotencyKey ||
    `run-${randomUUID().replaceAll("-", "").slice(0, 12)}`;
  if (!opts.idempotencyKey) {
    process.stderr.write(`Retry key: ${idempotencyKey}\n`);
  }
  const {
    agentRunExitCode,
    collectAgentRun,
    defaultAgentRunName,
    formatAgentRun,
    resolveAgentRunInterface,
    resolveAgentRunAccount,
  } = await import("./lib/agent-run.mjs");
  const backend = await backendProfileQueryContext(opts);
  const runParent = await resolveCliRunParent(opts, backend, clientRegistry, "dure.run.error");
  if (!runParent) return;
  if (opts.notify !== undefined && runParent.parent === undefined) {
    writeCliActionError(
      Object.assign(new Error("--notify needs a parent, and this Run records none (--no-parent, " +
        "or no calling agent on this backend). Name one with --parent, or drop --notify."), {
        code: "run_notify_parent_missing",
      }),
      opts,
      "dure.run-parent/v1",
      "dure.run.error",
    );
    return;
  }
  const explicitWorktreeName =
    typeof opts.worktree === "string" ? opts.worktree : undefined;
  const agentName =
    opts.name ||
    explicitWorktreeName ||
    defaultAgentRunName(providerId, idempotencyKey);
  const worktreeName =
    explicitWorktreeName
      ? explicitWorktreeName
      : legacyOptionStyle && opts.worktree !== false
        ? agentName
        : undefined;
  const worktree = worktreeName
    ? {
        kind: "dedicated",
        ...(opts.baseCommit !== undefined
          ? { base_commit_sha: opts.baseCommit }
          : {}),
        branch: opts.branch ?? `agent/${worktreeName}`,
      }
    : { kind: "project_root" };
  const projectPath = opts.projectSpecified
    ? undefined
    : backendProjectPathSelector(opts, backend, true);
  const deadlineMs =
    opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs);
  let runInterface;
  let executionProfile;
  try {
    executionProfile = await resolveAgentRunAccount({ descriptor: loadServer(), providerId, backendProfileId: backend.profile?.id ?? "local", account: opts.account, backend });
    runInterface = await resolveAgentRunInterface({
      // An inbox lives in a terminal Session, so a send delivery pins one.
      runtime: opts.sendDelivery === undefined ? opts.runtime : "terminal",
      descriptor: loadServer(),
      presenting: presentationTarget.state === "requested",
      profile: backend.profile,
    });
  } catch (error) {
    writeCliActionError(
      error,
      opts,
      "dure.run-presentation/v1",
      "dure.run.error",
      "client_preference_failed",
    );
    return;
  }
  const { report, presentationProject, interactionFallback } = await collectAgentRun({
    projectId: opts.project || undefined,
    projectPath,
    providerId,
    agentName,
    prompt: runPrompt,
    idempotencyKey,
    worktree,
    permissionOverride: opts.skipPermissions
      ? "bypass_approvals"
      : opts.permissionOverride,
    setupCommand: opts.setupCommand,
    includePresentationProject: presentationTarget.state === "requested" || loadServer()?.capabilities?.includes("agent.run_background_v1"),
    executionProfile,
    ...runInterface,
    parent: runParent.parent,
    sendDelivery: opts.sendDelivery,
    notify: opts.notify,
    backend,
    deadlineMs,
    verbose: opts.verbose === true,
  });
  if (interactionFallback) {
    process.stderr.write(
      `The execution host has no Dure-managed terminal integration for ${providerId}, ` +
        "so this Run uses its chat runtime instead. Pass --runtime terminal to require a terminal session.\n",
    );
  }
  const runExitCode = agentRunExitCode(report);
  if (runExitCode !== 0 && !hasPresentableAgentRuntime(report)) {
    // A receipt that did not succeed still gets the compact head when there
    // is one; a backend error report has no receipt and keeps its shape.
    writeAgentSpawnReport(
      report.receipt ? { summary: runReceiptSummary(report), ...report } : report,
      opts,
      {
        agentSpawnQueryExitCode: agentRunExitCode,
        formatAgentSpawnQuery: formatAgentRun,
      },
    );
    return;
  }
  let registration;
  try {
    registration = await registerAgentRunInBackground({ report, profile: backend.profile,
      projectPath: presentationProject?.root ?? projectPath, descriptor: loadServer() });
  } catch (error) {
    registration = {state:"failed",error:{code:error?.code ?? "run_background_registration_failed"}};
  }
  let presentation;
  try {
    presentation = await presentAgentRunRuntime({
      report,
      target: presentationTarget,
      profile: backend.profile,
      projectPath: presentationProject?.root ?? projectPath,
      descriptor: loadServer(),
    });
  } catch (error) {
    presentation = failedRunPresentation(
      error,
      presentationTarget.state === "requested",
    );
  }
  // The summary leads the receipt so agentId/sessionId/panelId/state are the
  // first keys an agent reads; every existing key keeps its name and place.
  const output = {
    summary: runReceiptSummary(report, presentation),
    ...report,
    presentation,
    ...(registration ? { registration } : {}),
  };
  process.stdout.write(
    opts.json
      ? `${JSON.stringify(output)}\n`
      : `${formatAgentRun(report)}\n${formatRunPresentation(presentation)}\n${registration?.state === "failed" ? `registration\tfailed (${registration.error.code}); inspect with dure runs show ${report.receipt.plan.agentId}\n` : ""}`,
  );
  process.exitCode = runCommandExitCode(runExitCode, presentation);
}

const WORKFLOW_DELEGATE_FIELDS = Object.freeze([
  "summary",
  "file",
  "instructions",
  "provider",
  "idempotencyKey",
]);

async function cmdWorkflowDelegate(opts) {
  const sources = [opts.file !== undefined, opts.stdin, opts.instructions !== undefined];
  if (
    opts.rest.length !== 1 ||
    opts.summary === undefined ||
    sources.filter(Boolean).length !== 1 ||
    opts.backendSpecified ||
    ["task", "dispatch", "generation", "result"].some((field) => opts[field] !== undefined)
  ) {
    fail(WORKFLOW_HELP);
  }
  let profile;
  try {
    const {
      currentHmuxSessionGeneration,
      WorkflowCompletionError,
    } = await import("./lib/workflow-completion.mjs");
    const { delegateWorkflowTask, formatWorkflowDelegation, MAX_TASK_INSTRUCTIONS_BYTES } =
      await import("./lib/workflow-delegation.mjs");
    // Refuse a non-Hmux caller before reading input or starting a backend.
    currentHmuxSessionGeneration(process.env, "workflow_delegate");
    let instructions = opts.instructions;
    if (instructions === undefined) {
      const { readUtf8Input, readUtf8Stdin } = await import("./lib/text-input.mjs");
      // CRLF folding can shrink the text; the exact bound is checked after it.
      const readLimit = MAX_TASK_INSTRUCTIONS_BYTES * 2;
      try {
        instructions = opts.stdin
          ? await readUtf8Stdin(readLimit)
          : readUtf8Input(opts.file, readLimit);
      } catch (error) {
        throw new WorkflowCompletionError(
          /exceeds/u.test(error?.message ?? "")
            ? "workflow_delegate_instructions_invalid"
            : "workflow_delegate_instructions_unreadable",
          { cause: error },
        );
      }
    }
    const { selectBackendProfileForRequest } = await import("./lib/local-backend.mjs");
    const { loadSessionClientProjection } = await import("./lib/client-registry.mjs");
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: CLI_SCRIPT_PATH,
      environment: process.env,
    });
    profile = selection.profile;
    const report = await delegateWorkflowTask({
      summary: opts.summary,
      instructions,
      providerId: opts.provider,
      idempotencyKey: opts.idempotencyKey,
      environment: process.env,
      backend: selection,
      registry: loadSessionClientProjection({ registryPath: REG }),
    });
    process.stdout.write(
      `${opts.json ? JSON.stringify(report) : formatWorkflowDelegation(report)}\n`,
    );
  } catch (error) {
    const { LocalBackendError, localBackendErrorReport } = await import(
      "./lib/local-backend.mjs"
    );
    const { formatWorkflowDelegationError, workflowDelegationErrorReport } = await import(
      "./lib/workflow-delegation.mjs"
    );
    const report =
      error instanceof LocalBackendError
        ? localBackendErrorReport(error)
        : workflowDelegationErrorReport(error, profile);
    process.stderr.write(
      opts.json
        ? `${JSON.stringify(report)}\n`
        : `\x1b[31m${formatWorkflowDelegationError(report)}\x1b[0m\n`,
    );
    process.exitCode = 2;
  }
}

async function cmdWorkflow(sub, opts) {
  if (sub === "delegate") return await cmdWorkflowDelegate(opts);
  if (
    !["done", "show"].includes(sub) ||
    opts.stdin ||
    WORKFLOW_DELEGATE_FIELDS.some((field) => opts[field] !== undefined) ||
    opts.rest.length !== 1 ||
    !opts.task ||
    !opts.dispatch ||
    !opts.generation ||
    (sub === "done" && opts.backendSpecified) ||
    (sub === "show" && opts.result !== undefined)
  ) {
    fail(WORKFLOW_HELP);
  }
  let profile;
  try {
    const { selectBackendProfileForRequest } = await import(
      "./lib/local-backend.mjs"
    );
    const { resolveBackendSshReferencesFromEnvironment } = await import(
      "./lib/backend-ssh-references.mjs"
    );
    const {
      completeDelegatedWorkflow,
      currentHmuxSessionGeneration,
      formatWorkflowCompletion,
      formatWorkflowReceipt,
      readDelegatedWorkflow,
    } = await import("./lib/workflow-completion.mjs");
    if (sub === "done") currentHmuxSessionGeneration(process.env);
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: CLI_SCRIPT_PATH,
      environment: process.env,
      explicitId: opts.backendSpecified ? opts.backend : undefined,
    });
    profile = selection.profile;
    const report =
      sub === "done"
        ? await completeDelegatedWorkflow({
            taskId: opts.task,
            dispatchId: opts.dispatch,
            generation: opts.generation,
            result: opts.result,
            environment: process.env,
            backend: selection,
          })
        : await readDelegatedWorkflow({
            taskId: opts.task,
            dispatchId: opts.dispatch,
            generation: opts.generation,
            backend: {
              profile: selection.profile,
              transportOptions: {
                resolveSshReferences: (references) =>
                  resolveBackendSshReferencesFromEnvironment(references),
              },
            },
          });
    process.stdout.write(
      `${
        opts.json
          ? JSON.stringify(report)
          : sub === "done"
            ? formatWorkflowCompletion(report)
            : formatWorkflowReceipt(report)
      }\n`,
    );
  } catch (error) {
    const { LocalBackendError, localBackendErrorReport } = await import(
      "./lib/local-backend.mjs"
    );
    const { workflowCompletionErrorReport } = await import(
      "./lib/workflow-completion.mjs"
    );
    const report =
      error instanceof LocalBackendError
        ? localBackendErrorReport(error)
        : workflowCompletionErrorReport(error, profile);
    process.stderr.write(
      opts.json
        ? `${JSON.stringify(report)}\n`
        : `\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`,
    );
    process.exitCode = 2;
  }
}

async function cmdSpaces(sub, opts) {
  const action = sub;
  const spaceId = opts.rest[1];
  if (
    !["list", "show"].includes(action) ||
    (action === "list" && opts.rest.length !== 1) ||
    (action === "show" && (opts.rest.length !== 2 || !spaceId))
  ) {
    fail(
      "Usage: dure spaces list [--backend ID] [--json] [--deadline-ms N] [--probe-budget-ms N]\n" +
        "        dure spaces show <id-or-name> [--backend ID] [--json]",
    );
  }
  const { formatSpaceQuery, spaceQueryExitCode } = await import(
    "./lib/space-query.mjs"
  );
  const report = await collectSpaceReport(action, spaceId, opts);
  process.stdout.write(
    (opts.json ? JSON.stringify(report) : formatSpaceQuery(report)) + "\n",
  );
  process.exitCode = spaceQueryExitCode(report);
}

/** The Space projection `dure spaces` prints and pane close selections read. */
async function collectSpaceReport(action, spaceId, opts = {}) {
  const { loadSessionClientProjection } = await import(
    "./lib/session-query.mjs"
  );
  const { collectSpaceQuery } = await import("./lib/space-query.mjs");
  const { registry, backend } = await sessionQueryContext(
    opts,
    loadSessionClientProjection,
  );
  return collectSpaceQuery({
    action,
    spaceId,
    registry,
    sessionQuery: {
      hmuxCommand: hmuxCommand(),
      deadlineMs:
        opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
      probeBudgetMs:
        opts.probeBudgetMs === undefined
          ? undefined
          : Number(opts.probeBudgetMs),
      backend,
    },
  });
}

async function confirmWorkspaceImport(opts) {
  if (opts.yes) return;
  if (!process.stdin.isTTY || !process.stdout.isTTY) {
    fail("workspace import apply requires --yes.");
  }
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  const answer = await rl.question("Create desktops and panes using the reviewed configuration? [y/N] ");
  rl.close();
  if (!/^y(es)?$/i.test(String(answer).trim())) fail("Workspace import was cancelled.");
}

async function cmdWorkspace(opts) {
  const [section, action] = opts.rest;
  if (section !== "import" || !["preview", "status", "apply"].includes(action)) {
    process.stdout.write(
      "dure workspace import preview [--json]\n" +
        "dure workspace import status [--json]\n" +
        "dure workspace import apply --plan-token TOKEN --yes [--json]\n",
    );
    return;
  }
  if (action === "preview") {
    const payload = await requestAppControl("/workspace/import/preview");
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(payload.preview)}\n`);
      return;
    }
    const preview = payload.preview;
    process.stdout.write(
      `${preview.desktopCount} desktop · ${preview.paneCount} pane\n` +
        `plan token: ${preview.planToken}\n` +
        `Apply: dure workspace import apply --plan-token ${preview.planToken} --yes\n`,
    );
    return;
  }
  if (action === "status") {
    const payload = await requestAppControl("/workspace/import/status");
    process.stdout.write(
      `${JSON.stringify(payload.status, null, opts.json ? 0 : 2)}\n`,
    );
    return;
  }
  const token = String(opts.planToken || "").trim();
  if (!token) fail("workspace import apply requires --plan-token.");
  await confirmWorkspaceImport(opts);
  const payload = await requestAppControl("/workspace/import/apply", {
    planToken: token,
    confirm: true,
  });
  process.stdout.write(
    `${JSON.stringify(payload.receipt, null, opts.json ? 0 : 2)}\n`,
  );
}

/** Reports `dure stop` from the app's answer. An Agent the app does not
 * present, or any Agent on a host without the app, continues through its
 * backend Run record. */
async function reportAgentStop(name, opts, receipt, httpOk) {
  const { agentStopReport, collectRunRecordStop, formatAgentStopReport, stopsRunRecord } =
    await import("./lib/agent-stop-command.mjs");
  const report = stopsRunRecord(receipt, opts)
    ? agentStopReport(await collectRunRecordStop({ selector: name, appReceipt: receipt,
      resolveBackend: () => backendProfileQueryContext(
        opts.backend === undefined ? {} : { backendSpecified: true, backend: opts.backend }) }), true)
    : agentStopReport(receipt, httpOk);
  const output = opts.json ? JSON.stringify(report) : formatAgentStopReport(report, name);
  (opts.json || report.ok ? process.stdout : process.stderr).write(`${output}\n`);
  if (!report.ok) process.exitCode = 1;
}

// Legacy terminal adoption ended with the legacy PTY runtime: saved Agents
// load as Hmux sessions, and the app no longer answers hmux.adopt.
function legacyAdoptionRefusal(sub) {
  const code = "hmux_adopt_retired";
  const ended = `dure hmux ${sub} was retired with the legacy terminal runtime`;
  return Object.assign(
    new Error(
      `${ended}, and this request was not sent to the app. ` +
        "To resume an Agent's exact conversation on a new Host, run dure client pane state <panel-id> " +
        "and, when the pane offers refresh, dure client pane act <panel-id> refresh. " +
        "For an Agent the backend manages, use dure hmux rehost --name <project/agent>.",
    ),
    { code },
  );
}

async function cmdHmux(sub, opts) {
  const action = sub;
  if (action === "adopt" || action === "migrate") {
    writeCliActionError(legacyAdoptionRefusal(action), opts, "dure.hmux/v1", "dure.hmux.error");
    return;
  }
  if (action === "rehost") {
    try { assertNoConversationProjectOptions(opts); } catch (error) {
      writeCliActionError(error, opts, "dure.hmux/v1", "dure.hmux.error");
      return;
    }
  }
  if (action === "rehost" && opts.rest[1] === "publish") {
    const { runManagedRehostPublication } = await import("./lib/managed-rehost-publication.mjs");
    return runManagedRehostPublication(opts, () => backendProfileQueryContext(opts));
  }
  if (action === "rehost" && opts.rest[1] === "finish") {
    const { runManagedRehostFinish } = await import("./lib/managed-rehost-named.mjs");
    return runManagedRehostFinish(opts, () => backendProfileQueryContext(opts), hmuxCommand());
  }
  if (action === "rehost" && opts.rest[1] === "status") {
    const { runManagedRehostStatus } = await import("./lib/managed-rehost-status.mjs");
    return runManagedRehostStatus(opts, hmuxCommand());
  }
  if (action === "rehost" && (opts.rest[1] === "start" || opts.rest[1] === "retry")) {
    const { runManagedRehostCommand } = await import("./lib/managed-rehost-command.mjs");
    return runManagedRehostCommand(opts, hmuxCommand());
  }
  if (action === "rehost") {
    const { isManagedRehostNameRequest, runManagedRehostPreview } = await import("./lib/managed-rehost-preview.mjs");
    if (isManagedRehostNameRequest(opts)) {
      if (opts.confirmRestart) {
        const { runManagedRehostNamed } = await import("./lib/managed-rehost-named.mjs");
        return runManagedRehostNamed(opts, REG, () => backendProfileQueryContext(opts), hmuxCommand());
      }
      return runManagedRehostPreview(opts, REG, () => backendProfileQueryContext(opts), hmuxCommand());
    }
    if (opts.backendSpecified || process.env.DURE_BACKEND_PROFILE?.trim()) {
      fail("rehost_backend_execution_unavailable: legacy named execution cannot use a selected backend. Use the saved exact start/status/publish commands; this request was not sent to the app.");
    }
  }
  if (
    action !== "attach" &&
    action !== "upgrade" &&
    action !== "rehost" &&
    action !== "convert" &&
    action !== "stop"
  ) {
    process.stdout.write(
      "dure hmux attach --name <exact-name> [--space-id ID] [--desktop-id ID (deprecated)] [--target-panel-id ID]\n" +
        "dure hmux upgrade --name <exact-name> --target-panel-id ID --confirm-restart\n" +
        "dure hmux rehost --name <project/agent> [--backend ID] [--confirm-restart] [--json]  # local preview; confirmation wakes a dormant runtime or rehosts its native source and publishes the binding\n" +
        "dure hmux rehost --name <project/agent> [--target-panel-id ID] [--conversation-id ID | --fresh] [--permission-mode <default|skip_permissions>] [--existing-session ID | --operation-id ID] [--confirm-restart] [--json]  # legacy app-owned execution/recovery\n" +
        "dure hmux rehost status [<original-session-id> --workspace ID] --operation-id ID [--json]  # local, read-only; no app required\n" +
        "dure hmux rehost start <original-session-id> --workspace ID --operation-id ID --confirm-restart [--json]  # local, same conversation and settings\n" +
        "dure hmux rehost retry [<original-session-id> --workspace ID] --operation-id ID --confirm-restart [--json]  # resume an existing local operation\n" +
        "dure hmux rehost publish <agent-id> --from-session <original-session-id> --workspace ID --operation-id ID [--backend ID] [--json]  # publish completion; never restarts a provider\n" +
        "dure hmux rehost finish <agent-id> --from-session <original-session-id> --workspace ID --operation-id ID --confirm-restart [--backend ID] [--json]  # wait on that local operation, then publish it once\n" +
        "Rehost keeps the original working folder; --project, --path and --cwd are unsupported.\n" +
        "start and retry wait up to a minute for an operation Hmux is still applying; if it is still running they exit 0 with state running and its status command.\n" +
        "A confirmed --name restart is finished (exit 0) only after its binding is published; while Hmux is still applying it, it exits 75 with state running and its finish/status/publish commands.\n" +
        "A preview or confirmed restart of an Agent whose source Hmux already holds a restart for continues that operation instead of starting another.\n" +
        "finish never starts an operation: it exits 0 once published, 75 while Hmux is still applying it, and 1 otherwise; repeat it until it exits 0.\n" +
        "dure hmux convert --name <session> --target-panel-id ID --to <managed|standalone> [--agent-name NAME] [--confirm-restart]\n" +
        "dure hmux stop --name <agent-name-or-id> [--target-panel-id ID] [--yes] [--json]  # alias for dure stop\n",
    );
    return;
  }
  const name = (opts.name || opts.rest[1] || "").trim();
  if (!name) {
    fail(`hmux ${action} requires --name <exact-name>.`);
  }
  if (action === "upgrade" && !opts.targetPanelId) {
    fail("hmux upgrade requires --target-panel-id <existing-pane-id>.");
  }
  if (action === "convert") {
    if (!opts.targetPanelId) {
      fail("hmux convert requires --target-panel-id <existing-pane-id>.");
    }
    if (opts.to !== "managed" && opts.to !== "standalone") {
      fail("hmux convert requires --to <managed|standalone>.");
    }
  }
  if (
    opts.permissionMode !== undefined &&
    opts.permissionMode !== "default" &&
    opts.permissionMode !== "skip_permissions"
  ) {
    fail("--permission-mode must be default or skip_permissions.");
  }
  // A3: stop은 파괴적 라우트 — 서버가 confirm 없이는 428로 거절한다.
  // 대화형이면 확인을 받고, 스크립트에서는 --yes 를 명시하게 한다.
  if (action === "stop" && !opts.yes) {
    if (process.stdin.isTTY && process.stdout.isTTY) {
      const rl = createInterface({ input: process.stdin, output: process.stdout });
      // Ctrl-D(close)는 question promise가 영원히 안 풀리고, Ctrl-C(SIGINT)는
      // 리스너가 없으면 readline이 삼킨다 — 둘 다 빈 답(=취소)으로 수렴시킨다.
      const answer = await new Promise((resolve) => {
        rl.on("close", () => resolve(""));
        rl.on("SIGINT", () => {
          rl.close();
          resolve("");
        });
        void rl
          .question(`Stop the provider for session '${name}'? [y/N] `)
          .then(resolve);
      });
      rl.close();
      if (!/^y(es)?$/i.test(String(answer).trim())) fail("Stopping was cancelled.");
    } else {
      fail("hmux stop is destructive. Non-interactive execution requires --yes.");
    }
  }
  const srv = loadServer();
  if (!srv && action === "stop") {
    // A headless host runs no app, so nothing there presents the Agent.
    const { appServerMissingReceipt } = await import("./lib/agent-stop-command.mjs");
    return await reportAgentStop(name, opts, appServerMissingReceipt(), false);
  }
  if (!srv) {
    fail(`The app server was not found. Hmux pane ${action} requires the Dure app to be running.`);
  }
  const body = { name };
  try {
    Object.assign(body, clientSpaceIdentityPayload(opts));
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }
  if (opts.targetPanelId) body.targetPanelId = opts.targetPanelId;
  if (opts.conversationId) body.conversationId = opts.conversationId;
  if (opts.fresh) body.freshStart = true;
  if (opts.operationId) body.operationId = opts.operationId;
  if (opts.existingSessionId) body.existingSessionId = opts.existingSessionId;
  if (opts.permissionMode) body.permissionMode = opts.permissionMode;
  if (opts.windowLabel) body.windowLabel = opts.windowLabel;
  if (opts.cwd) body.cwd = opts.cwd;
  if (opts.to) body.to = opts.to;
  if (opts.agentName) body.agentName = opts.agentName;
  if (opts.confirmRestart) body.confirmRestart = true;

  if (action === "stop") body.confirm = true;

  const res = await loopbackFetch(`http://127.0.0.1:${srv.port}/hmux/${action}`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${srv.token}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify(body),
  }).catch((error) => fail(`App server request failed: ${error.message}`));
  const receipt = await res.json().catch(() => null);
  if (action === "stop") return await reportAgentStop(name, opts, receipt, res.ok);
  const permissionRelaunch = receipt?.permissionModeRelaunch;
  if (permissionRelaunch?.outcome === "preview") {
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(permissionRelaunch)}\n`);
    } else {
      process.stdout.write(
        `preview: ${name} permission ${permissionRelaunch.currentMode} → ${permissionRelaunch.targetMode}` +
          ` · provider process restart\n` +
          "The exact conversation, worktree, Agent pane, and active Dispatch stay attached.\n" +
          "Add --confirm-restart to the same command to confirm.\n",
      );
    }
    return;
  }
  if (!res.ok || !receipt?.ok) {
    const conversationId =
      receipt?.rehost?.conversationId ??
      receipt?.conversion?.conversationId;
    const exactConversation = conversationId
      ? `\n  exact conversation: ${conversationId}`
      : "";
    fail(
      `${receipt?.error?.message || `Hmux ${action} was rejected (HTTP ${res.status})`}` +
        exactConversation,
    );
  }
  if (permissionRelaunch?.outcome === "relaunched") {
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(permissionRelaunch)}\n`);
    } else {
      process.stdout.write(
        `\x1b[32m✓\x1b[0m ${name} permission ${permissionRelaunch.currentMode} → ${permissionRelaunch.targetMode}` +
          ` · provider restarted (${permissionRelaunch.sourceSessionId} → ${permissionRelaunch.targetSessionId})\n`,
      );
    }
    return;
  }
  if (action === "convert" && receipt.preview === true) {
    const conversion = receipt.conversion;
    process.stdout.write(
      `preview: ${name} → ${conversion.targetClass}` +
        ` · conversation ${conversion.conversationId}` +
        `\nAdd --confirm-restart to the same command to confirm the restart transition.\n`,
    );
    return;
  }
  const pane = receipt.pane;
  const operation = receipt.upgrade ?? receipt.rehost ?? receipt.conversion;
  const outcome = operation ? ` · ${operation.outcome}` : "";
  const conversationId =
    receipt.rehost?.conversationId ??
    receipt.conversion?.conversationId;
  const conversation = conversationId
    ? ` · conversation ${conversationId}`
    : "";
  if (!pane && operation?.presentation === "pending") {
    const replacement = operation.replacementSession;
    const replacementIdentity = replacement?.sessionId
      ? ` (${replacement.sessionId}${replacement.workspaceId ? `, ${replacement.workspaceId}` : ""})`
      : "";
    process.stdout.write(
      `\x1b[32m✓\x1b[0m ${name} runtime rehost committed${replacementIdentity}` +
        ` · pane projection pending${outcome}${conversation}\n`,
    );
    return;
  }
  if (!pane) fail(`The Hmux ${action} response is missing its pane projection.`);
  process.stdout.write(
    `\x1b[32m✓\x1b[0m ${name} → ${pane.spaceId || pane.desktopId}/${pane.panelId}` +
      ` (${pane.sessionId}, ${pane.workspaceId})${outcome}${conversation}\n`,
  );
}

async function cmdPerf(sub, opts) {
  try {
    const output = await runPerformanceCommand(sub, opts, loadServer());
    process.stdout.write(`${output}\n`);
  } catch (error) {
    fail(error.message);
  }
}

async function cmdAttach(opts) {
  if (opts.rest.length !== 1 || !opts.rest[0] || !opts.workspace) {
    process.stderr.write(
      "\x1b[31mdure_attach_argument_invalid: usage: dure attach <session-id> --workspace <workspace-id> [--backend ID]\x1b[0m\n",
    );
    process.exitCode = 2;
    return;
  }
  const { attachManagedSession, formatSessionAttachError } = await import(
    "./lib/session-attach.mjs"
  );
  const backendRequested =
    opts.backendSpecified || Boolean(process.env.DURE_BACKEND_PROFILE?.trim());
  const backend = backendRequested
    ? await backendProfileQueryContext(opts)
    : null;
  try {
    await attachManagedSession({
      backend,
      hmuxCommand: hmuxCommand(),
      sessionId: opts.rest[0],
      workspaceId: opts.workspace,
    });
  } catch (error) {
    process.stderr.write(`\x1b[31m${formatSessionAttachError(error)}\x1b[0m\n`);
    process.exitCode = 2;
  }
}

async function cmdTui(opts) {
  if (
    opts.rest.length !== 0 ||
    opts.workspace !== undefined ||
    (opts.allBackends && opts.backendSpecified)
  ) {
    process.stderr.write(
      "\x1b[31mdure_tui_argument_invalid: usage: dure tui [--backend ID | --all-backends]\x1b[0m\n",
    );
    process.exitCode = 2;
    return;
  }
  const {
    attachAgentRow,
    collectManagedAgents,
    formatSessionTuiError,
    rememberBackendContexts,
    runSessionTui,
  } = await import("./lib/session-tui.mjs");
  const { loadSessionClientProjection } = await import("./lib/client-registry.mjs");
  // Across backends, as with dure ls, DURE_BACKEND_PROFILE does not narrow the list.
  const allBackends = opts.allBackends === true;
  const backendRequested = !allBackends &&
    (opts.backendSpecified || Boolean(process.env.DURE_BACKEND_PROFILE?.trim()));
  const backend = backendRequested
    ? await backendProfileQueryContext(opts)
    : null;
  const resolveBackend = allBackends
    ? rememberBackendContexts((id) =>
        backendProfileQueryContext({ backendSpecified: true, backend: id }),
      )
    : undefined;
  // Refuse an invalid client identity here, not from a refresh that the list
  // would report as a failed read.
  const clientId = sessionQueryClientId();
  try {
    await runSessionTui({
      allBackends,
      attach: attachAgentRow({ backend, hmuxCommand: hmuxCommand(), resolveBackend }),
      collect: collectManagedAgents({
        allBackends,
        backend,
        hmuxCommand: hmuxCommand(),
        resolveBackend,
        loadRegistry: () =>
          loadSessionClientProjection({ registryPath: REG, clientId }),
      }),
    });
  } catch (error) {
    process.stderr.write(`\x1b[31m${formatSessionTuiError(error)}\x1b[0m\n`);
    process.exitCode = 2;
  }
}

// ---------- durable orchestration client ----------

function nowMs() {
  return Date.now();
}

const ORCH_HELP = `dure orchestration — durable interaction service client

  orchestration events-canary --session-file PATH [--backend ID] [--json]
      Observe existing event delivery state without enrolling or acknowledging.
  orchestration tool <tool-name> [<arguments-json>] [--provider claude|codex] [--json]
      Run one dure-orchestration MCP tool from the shell when the provider could not
      connect the MCP server. Arguments are the MCP tool's own (default {}), and the
      same handler runs, so orchestration_context_get_current resolves this Session and
      orchestration_events_read '{"acknowledgement":{"through":N,"idempotencyKey":"K"}}'
      advances the local cursor checkpoint. The provider defaults to the one this shell
      runs under (Claude Code) or the only installed integration.
  orchestration invoke <method> <body-json> [--backend ID] [--json]
      Call the versioned orchestration API through the selected local/SSH backend.
      DURE_ORCHESTRATION_ENDPOINT selects a hosted HTTPS authority instead.
      Methods are dotted, for example interaction.open, interaction.get,
      interaction.progress, interaction.answer, events.read, dispatch.complete,
      dispatch.context.get. The body is the method's body without the MCP wrapper.
      events.read with an acknowledgement does not move the local cursor checkpoint;
      use 'orchestration tool orchestration_events_read' for that.
      dispatch.deadline.set: exact target, writeCapability, expectedDispatchRevision,
        idempotencyKey, dueAtMs (Unix ms or null to clear), changedAtMs, schemaVersion: 1.
      dispatch.deadline.get: exact target, readCapability, schemaVersion: 1.
      Copy capabilities/revision from dispatch context; see 'dure skills get dure'.
      Overdue deadlines queue coordinator attention; they never interrupt a worker.
  orchestration status [--json] [--repo PATH] [--backend ID]
  orchestration health [--json] [--repo PATH] [--backend ID]

Context lookup failures include reasonCode and disposition. retry_same keeps
the current Dispatch; it does not authorize a reset or a new Run. If the reason
is hmux_runtime_identity_changed, restart the Dure app that owns the backend
and reconnect the tools before retrying. See 'dure skills get dure'.

Legacy file-mailbox commands (send/inbox/check/ask/task/gate/reset/dispatch)
are retired. They never read or write ~/.dure/orchestration.json.`;

function cmdOrch(sub) {
  if (sub === undefined || sub === "help" || sub === "-h" || sub === "--help") {
    process.stdout.write(`${ORCH_HELP}\n`);
    return;
  }
  fail(
    `orchestration subcommand '${sub}' was retired with the file mailbox.\n` +
      "Use 'dure orchestration invoke' or the shared MCP client; terminal input is not an orchestration transport.",
  );
}

async function cmdSchedule(sub, opts) {
  const { runScheduleCli } = await import("./lib/schedule-cli.mjs");
  await runScheduleCli(sub, opts, { backendProfileQueryContext, backendProjectPathSelector, fail });
}

// ---------- hooks (Claude Code SessionStart 훅 등록/해제) ----------
// beads(bd prime)와 같은 메커니즘: settings.json의 SessionStart에
// `dure checkpoint --hook-json`을 등록해, Dure pane 안에서 뜨는 에이전트가
// 체크포인트 규율(현재 값 + 갱신 방법)을 세션 시작에 주입받게 한다.
// 훅 커맨드 자체가 pane 밖에서는 침묵하므로 전역 등록이 안전하다.
// 편집은 additive: 다른 훅(bd prime 등)은 절대 건드리지 않고, 제거는
// 정확히 이 커맨드 항목만 걷어낸다(설치/삭제 대칭).

const DURE_HOOK_COMMAND = "dure checkpoint --hook-json";

/** provider별 훅 파일 어댑터 — 실물로 검증된 형식만 담는다:
 *  claude(~/.claude/settings.json)와 codex 0.129+(~/.codex/hooks.json,
 *  matcher "startup|resume|clear", 출력 계약은 Claude와 동일 JSON — bd
 *  codex-hook 실물로 확인). gemini 등은 컨텍스트 주입 계약이 검증되는
 *  대로 항목 추가로 끝난다. 편집은 additive — 타 도구 훅 불가침. */
const HOOK_PROVIDERS = [
  {
    id: "claude",
    label: "Claude Code",
    directory: ".claude",
    file: "settings.json",
    entry: {
      matcher: "",
      hooks: [{ type: "command", command: DURE_HOOK_COMMAND }],
    },
  },
  {
    id: "codex",
    label: "Codex",
    directory: ".codex",
    file: "hooks.json",
    entry: {
      matcher: "startup|resume|clear",
      hooks: [{ type: "command", command: DURE_HOOK_COMMAND }],
    },
  },
  {
    // Gemini CLI: 같은 중첩 스키마의 hooks.SessionStart. additionalContext
    // 주입은 공식 훅 레퍼런스 + gemini-cli#15413(PR #15746로 수정)으로
    // 확인. 파일이 훅 전용이 아니라 일반 settings.json이므로 additive
    // 편집이 특히 중요하다(theme·계정 설정과 동거).
    id: "gemini",
    label: "Gemini",
    directory: ".gemini",
    file: "settings.json",
    entry: {
      hooks: [{ type: "command", command: DURE_HOOK_COMMAND }],
    },
  },
];

/** claude는 이 앱의 1차 provider라 항상 대상. 그 외는 해당 CLI의 설정
 *  디렉터리가 있을 때만 — 없는 도구의 설정 트리를 만들어주지 않는다. */
function providerPresent(provider, opts) {
  if (provider.id === "claude") return true;
  const base = opts.global ? homedir() : process.cwd();
  return existsSync(join(base, provider.directory));
}

function providerHookPath(provider, opts) {
  const base = opts.global ? homedir() : process.cwd();
  return join(base, provider.directory, provider.file);
}

function readHookSettings(path) {
  if (!existsSync(path)) return {};
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    fail(`${path} is not valid JSON and will not be modified.`);
  }
}

function dureHookRegistered(settings) {
  const groups = settings?.hooks?.SessionStart;
  if (!Array.isArray(groups)) return false;
  return groups.some((group) =>
    (group?.hooks ?? []).some((hook) => hook?.command === DURE_HOOK_COMMAND),
  );
}

function installProviderHook(provider, opts) {
  const target = providerHookPath(provider, opts);
  const settings = readHookSettings(target);
  if (dureHookRegistered(settings)) return { changed: false, target };
  settings.hooks = settings.hooks ?? {};
  settings.hooks.SessionStart = settings.hooks.SessionStart ?? [];
  settings.hooks.SessionStart.push(provider.entry);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, `${JSON.stringify(settings, null, 2)}\n`);
  return { changed: true, target };
}

function uninstallProviderHook(provider, opts) {
  const target = providerHookPath(provider, opts);
  const settings = readHookSettings(target);
  if (!dureHookRegistered(settings)) return { changed: false, target };
  settings.hooks.SessionStart = settings.hooks.SessionStart.map((group) => ({
    ...group,
    hooks: (group.hooks ?? []).filter(
      (hook) => hook?.command !== DURE_HOOK_COMMAND,
    ),
  })).filter((group) => (group.hooks ?? []).length > 0);
  if (settings.hooks.SessionStart.length === 0) {
    delete settings.hooks.SessionStart;
  }
  if (Object.keys(settings.hooks).length === 0) delete settings.hooks;
  writeFileSync(target, `${JSON.stringify(settings, null, 2)}\n`);
  return { changed: true, target };
}

function cmdHooks(sub, opts) {
  if (sub === "status" || !sub) {
    for (const provider of HOOK_PROVIDERS) {
      if (!providerPresent(provider, opts)) {
        process.stdout.write(`Skipped (not installed) ${provider.label}\n`);
        continue;
      }
      const target = providerHookPath(provider, opts);
      const registered = dureHookRegistered(readHookSettings(target));
      process.stdout.write(
        `${registered ? "\x1b[32m✓ Registered\x1b[0m" : "Not registered"} ${provider.label} — ${target}\n`,
      );
    }
    return;
  }
  if (sub === "install") {
    for (const provider of HOOK_PROVIDERS) {
      if (!providerPresent(provider, opts)) {
        process.stdout.write(`Skipped (not installed): ${provider.label}\n`);
        continue;
      }
      const { changed, target } = installProviderHook(provider, opts);
      process.stdout.write(
        changed
          ? `\x1b[32m✓\x1b[0m Registered ${provider.label} SessionStart hook: ${target}\n`
          : `Already registered (${provider.label}): ${target}\n`,
      );
    }
    process.stdout.write(
      "  Sessions started inside Dure panes receive the SessionStart hook context.\n",
    );
    return;
  }
  if (sub === "uninstall") {
    for (const provider of HOOK_PROVIDERS) {
      if (!providerPresent(provider, opts)) continue;
      const { changed, target } = uninstallProviderHook(provider, opts);
      process.stdout.write(
        changed
          ? `\x1b[32m✓\x1b[0m Removed ${provider.label} SessionStart hook: ${target}\n`
          : `Not registered (${provider.label}): ${target}\n`,
      );
    }
    return;
  }
  process.stdout.write("dure hooks <install|uninstall|status> [--global]\n");
}

// ---------- doctor (에이전트 환경 의존성 상태) ----------
// 설정 UI가 이 JSON을 읽어 설치 체크리스트를 그린다. 각 항목은 fix 명령을
// 함께 실어 UI 버튼이 그대로 실행할 수 있게 한다(단일 출처: CLI).

/**
 * Native terminal launches of Claude and Codex need the managed integration
 * document a Dure app publishes. The control plane runs the same check its
 * preflight runs; null state means this CLI's control plane cannot run it.
 */
async function terminalLaunchIntegrationDependency() {
  const { inspectProviderRuntimeIntegrations, integrationRequirementText } =
    await import("./lib/provider-runtime-integration.mjs");
  const { resolveLocalBackendExecutable } = await import("./lib/local-backend.mjs");
  let report = null;
  try {
    report = inspectProviderRuntimeIntegrations({
      controlPlanePath: resolveLocalBackendExecutable(CLI_SCRIPT_PATH),
      dureHome: DURE_ROOT,
    });
  } catch {
    report = null;
  }
  const state =
    report === null
      ? "unknown"
      : report.providers.every((provider) => provider.status === "current")
        ? "current"
        : "unavailable";
  return {
    id: "terminal-launch-integration",
    label: "terminal-session launch integration",
    ok: state === "current",
    state,
    document: report?.document ?? null,
    guidance:
      state === "unknown"
        ? "This CLI's control plane could not run the check."
        : "Terminal-session Runs need it; chat Runs (dure run --runtime chat) do not. Open the Dure app on this host once to publish it.",
    details: (report?.providers ?? []).map((provider) => ({
      provider: provider.providerId,
      status: provider.status,
      requirement: provider.requirement,
      reason:
        provider.requirement === null
          ? null
          : integrationRequirementText(provider.requirement),
    })),
  };
}

async function cmdEnvironmentDoctor(opts) {
  // Checkpoint discipline hooks retired 2026-08-27 — the SessionStart hook
  // now emits a no-op; doctor no longer nags anyone to install it.
  const hookDependencies = [];
  // Every shipped skill (cli/skills/<name>) on every present provider, via
  // the same inspectSkills() cmdSkills' `status` uses. dure-orchestration is
  // deliberately excluded: inspectSkills reports it in `external`, but this
  // report already carries it under the orchestration-integration dependency
  // above, with richer per-provider evidence — reporting it twice here would
  // give one fact two owners that can disagree.
  const skillsInspection = inspectSkills({ home: homedir() });
  const skillDetails = skillsInspection.skills.map((skill) => ({
    provider: skill.provider,
    name: skill.name,
    state: skill.state,
    target: skill.target,
    // Task 5's settings-page parser (src/lib/agents/agentEnvironment.ts)
    // compares these verbatim — `--global --provider <p>` in that exact
    // order — and silently drops the whole dependency if a single detail's
    // command does not match. Never reorder or reword these.
    fixCommand: `dure skills install ${skill.name} --global --provider ${skill.provider}`,
    updateCommand: `dure skills update ${skill.name} --global --provider ${skill.provider}`,
  }));
  const orchestrationIntegrations = inspectOrchestrationIntegrations({
    cliScriptPath: CLI_SCRIPT_PATH,
    channel: APP_CHANNEL,
    homeDirectory: homedir(),
    global: true,
  });
  const approvedRefreshProviders = new Set(
    approvedOrchestrationIntegrationRefreshProviders({
      cliScriptPath: CLI_SCRIPT_PATH,
      channel: APP_CHANNEL,
      homeDirectory: homedir(),
      global: true,
    }),
  );
  const report = {
    schemaVersion: 1,
    cli: { path: process.argv[1] ?? null },
    dependencies: [
      {
        id: "orchestration-integration",
        label: "durable orchestration integration",
        ok: orchestrationIntegrations.every(
          (integration) => integration.status === "current",
        ),
        fixCommand:
          "dure integration install --global --approve-global-config",
        updateCommand:
          "dure integration update --global --approve-global-config",
        uninstallCommand:
          "dure integration uninstall --global --approve-global-config",
        details: orchestrationIntegrations.map((integration) => ({
          provider: integration.provider,
          status: integration.status,
          installRoot: integration.installRoot,
          installRootRef: integration.installRootRef,
          version: integration.version,
          digest: integration.digest,
          channel: integration.channel,
          transportRef: integration.transportRef,
          capabilities: integration.capabilities,
          fixCommand:
            `dure integration install --global --provider ${integration.provider} --approve-global-config`,
          updateCommand:
            `dure integration update --global --provider ${integration.provider} --approve-global-config`,
          uninstallCommand:
            `dure integration uninstall --global --provider ${integration.provider} --approve-global-config`,
          refreshCommand:
            integration.status === "outdated" &&
            approvedRefreshProviders.has(integration.provider)
              ? `dure integration refresh --global --provider ${integration.provider}`
              : null,
        })),
      },
      ...hookDependencies,
      await terminalLaunchIntegrationDependency(),
      {
        id: "dure-skills",
        label: "Dure skills",
        ok: skillDetails.every((detail) => detail.state === "current"),
        fixCommand: "dure skills install --global",
        updateCommand: "dure skills update --all --global",
        details: skillDetails,
      },
    ],
  };
  if (opts.json) {
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    return;
  }
  for (const dep of report.dependencies) {
    const mark = dep.ok
      ? "\x1b[32m✓\x1b[0m"
      : dep.state === "unknown"
        ? "\x1b[33m?\x1b[0m"
        : "\x1b[31m✗\x1b[0m";
    process.stdout.write(
      `${mark} ${dep.label}` +
        (dep.ok ? "\n" : ` — ${dep.fixCommand ?? dep.guidance}\n`),
    );
    if (!dep.ok && dep.id === "terminal-launch-integration") {
      for (const detail of dep.details) {
        if (detail.status !== "current") {
          process.stdout.write(
            `    ${detail.provider} — ${detail.requirement}` +
              `${detail.reason === null ? "" : `: ${detail.reason}`}` +
              `${dep.document === null ? "" : ` (${dep.document})`}\n`,
          );
        }
      }
    }
    if (!dep.ok && dep.id === "dure-skills") {
      for (const detail of dep.details) {
        if (detail.state !== "current") {
          process.stdout.write(`    ${detail.provider}/${detail.name} — ${detail.state}\n`);
        }
      }
    }
  }
}

async function cmdIntegration(sub, opts) {
  const action = sub || "status";
  if (!new Set(["install", "update", "refresh", "uninstall", "status"]).has(action)) {
    fail(
      "Usage: dure integration <install|update|refresh|uninstall|status> [--global --approve-global-config] [--provider codex|claude] [--remote --backend ID] [--json]",
    );
  }
  if (opts.rest.length > 1) {
    fail("Too many integration arguments.");
  }
  if (opts.backendSpecified && !opts.remote) {
    fail("Integration --backend requires --remote.");
  }
  if (action === "refresh" && opts.remote) {
    fail("Approved integration refresh is local-only.");
  }
  if (
    opts.remote &&
    (opts.installRoot !== undefined || opts.transportRef !== undefined)
  ) {
    fail("Remote integration derives its install and transport references.");
  }
  try {
    const common = {
      cliScriptPath: CLI_SCRIPT_PATH,
      channel: APP_CHANNEL,
      homeDirectory: homedir(),
      dureHome: DURE_ROOT,
      global: Boolean(opts.global),
      provider: opts.provider,
      installRoot: opts.installRoot,
      transportRef: opts.transportRef,
      approval: Boolean(opts.approveGlobalConfig),
    };
    const receipts = opts.remote
      ? await runRemoteOrchestrationIntegration({
          action,
          approval: common.approval,
          backend: opts.backend,
          channel: common.channel,
          cliScriptPath: common.cliScriptPath,
          global: common.global,
          provider: common.provider,
        })
      : runOrchestrationIntegrationAction(action, common);
    if (opts.json) {
      process.stdout.write(`${JSON.stringify({ schemaVersion: 1, receipts }, null, 2)}\n`);
      return;
    }
    for (const receipt of receipts) {
      process.stdout.write(
        `${receipt.provider}: ${receipt.status}\n` +
          `  root: ${receipt.installRoot}\n` +
          `  version: ${receipt.version ?? "-"}\n` +
          `  digest: ${receipt.digest ?? "-"}\n` +
          `  channel: ${receipt.channel ?? "-"}\n` +
          `  transport: ${receipt.transportRef ?? "-"}\n` +
          `  capabilities: ${(receipt.capabilities ?? []).join(", ") || "-"}\n`,
      );
    }
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }
}

// ---------- skills (에이전트에 dure 사용법 스킬 설치) ----------
// 번들된 SKILL.md를 Claude Code 스킬 디렉터리에 설치해, 스폰된 에이전트가
// 오케스트레이션 CLI를 쓸 줄 알게 한다.

function skillSrcDir() {
  return join(dirname(fileURLToPath(import.meta.url)), "skills");
}

// Skills Dure ships from somewhere other than cli/skills. Listing only the
// bundle directory under-reports what an agent actually has installed, so
// name these and the command that owns each one instead of staying silent.
const EXTERNAL_SKILLS = [
  { name: "dure-orchestration", install: "dure integration install" },
];

// The providers the receipted install lifecycle (status/install --global/
// update/remove) knows about. Matches cli/lib/skill-install.mjs's own table;
// kept here too since this file decides *which* providers to touch for a
// given --provider flag, a policy skill-install.mjs deliberately does not
// infer for itself (see installSkill's createProviderHome doc comment there).
const SKILL_PROVIDERS = ["claude", "codex"];

/** Reports a usage problem on stderr and marks the process failed without a
 *  hard `process.exit` — the `process.exitCode = N; return;` convention this
 *  file already uses elsewhere (e.g. the feedback and orch-invoke commands),
 *  rather than the CLI-wide `fail()`, which always exits 1. Every call site
 *  must `return` immediately afterward; this function does not stop execution
 *  on its own. */
function skillUsageError(message) {
  process.stderr.write(`${message}\n`);
  process.exitCode = 2;
}

function skillErrorMessage(error) {
  return error instanceof Error ? error.message : String(error);
}

/** The bundled skill names under `src`: the same filter `dure skills list`
 *  already applies (a subdirectory containing a SKILL.md), sorted so install
 *  --all and update --all have a deterministic order. */
function shippedSkillNames(src) {
  let names = [];
  try {
    names = readdirSync(src).filter((n) => existsSync(join(src, n, "SKILL.md")));
  } catch {}
  return names.sort();
}

/**
 * Resolves `--provider` into the providers to touch and whether an absent
 * provider home should be created for a write. `all` (the default) is an
 * implicit selection: an absent provider is skipped rather than conjured for
 * a tool this machine may never run. Naming a provider explicitly is the
 * user asking for it in as many words, so its home is created if missing —
 * this is the policy decision cli/lib/skill-install.mjs's `createProviderHome`
 * leaves to its caller. Reports its own usage error (exit 2) and returns
 * `null` for an unrecognized value; every call site must `return` immediately
 * on `null`.
 */
function resolveSkillProviders(opts) {
  const requested = opts.provider ?? "all";
  if (requested === "all") return { providers: SKILL_PROVIDERS, explicit: false };
  if (SKILL_PROVIDERS.includes(requested)) return { providers: [requested], explicit: true };
  skillUsageError(`Unknown --provider '${requested}'. Use claude, codex, or all.`);
  return null;
}

function formatSkillsStatusLines(inspection) {
  const lines = [];
  for (const entry of inspection.skills) {
    lines.push(`  ${entry.name} (${entry.provider}): ${entry.state}`);
  }
  for (const entry of inspection.external) {
    lines.push(
      `  ${entry.name} (${entry.provider}): ${entry.present ? "present" : "absent"} — install: ${entry.installCommand}`,
    );
  }
  for (const entry of inspection.skipped) {
    lines.push(`  ${entry.provider}: skipped (${entry.reason})`);
  }
  return lines.length ? lines.join("\n") : "  (none)";
}

function cmdSkills(reg, sub, opts) {
  const src = skillSrcDir();
  if (sub === "get") {
    // Validate the raw request: the legacy option parser consumes unknown
    // flags, which must not turn a requested reference into a different guide.
    const args = invocationArguments.slice(1).filter((arg) => arg !== "--json");
    const name = args[1];
    if (args.length !== 2 || args[0] !== "get" || !/^[a-z][a-z0-9-]*$/.test(name ?? "")) {
      skillUsageError("Usage: dure skills get <name> [--json]");
      return;
    }
    if (!shippedSkillNames(src).includes(name)) {
      skillUsageError(`Bundled skill '${name}' was not found. List skills with: dure skills list`);
      return;
    }
    // These installed skills are discovery stubs. Their full guides must be
    // present in this same CLI bundle; never fall back to the stub on damage.
    const file = ["dure", "dure-browser"].includes(name) ? "GUIDE.md" : "SKILL.md";
    let markdown;
    try {
      markdown = readFileSync(join(src, name, file), "utf8");
    } catch {
      skillUsageError(`Bundled guide '${name}' is unreadable. Update this Dure CLI installation.`);
      return;
    }
    const { packageVersion, buildId } = currentCliIdentity();
    process.stdout.write(opts.json
      ? `${JSON.stringify({ schemaVersion: 1, name, cli: { packageVersion, buildId }, markdown })}\n`
      : markdown);
    return;
  }
  if (sub === "list" || !sub) {
    let names = [];
    try {
      names = readdirSync(src).filter((n) => existsSync(join(src, n, "SKILL.md")));
    } catch {}
    process.stdout.write(
      "Bundled skills:\n" +
        (names.length ? names.map((n) => "  " + n).join("\n") : "  (none)") +
        "\n\nRead this CLI's guide: dure skills get <name> [--json]\n" +
        "Install: dure skills install [name] [--global] (omit the name with --global to install every bundled skill)\n" +
        EXTERNAL_SKILLS.map(
          (skill) =>
            `\nShipped separately:\n  ${skill.name}\n\nInstall: ${skill.install}\n`,
        ).join(""),
    );
    return;
  }
  if (sub === "path") {
    process.stdout.write(src + "\n");
    return;
  }
  if (sub === "status") {
    // Always the real (home-based) provider lifecycle — there is no
    // project-scoped notion of "status" the way install has a legacy
    // per-cwd mode; see the module-level notes on cmdSkills' install branch.
    const inspection = inspectSkills({});
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(inspection, null, 2)}\n`);
      return;
    }
    process.stdout.write(`Skills:\n${formatSkillsStatusLines(inspection)}\n`);
    return;
  }
  if (sub === "install") {
    const explicitName = opts.rest[1];
    if (!opts.global) {
      // Legacy project-scoped install, byte-for-byte unchanged from before
      // the receipt lifecycle existed: a single file under
      // <cwd>/.claude/skills, no provider fan-out and no receipt.
      // scripts/skills-commands.test.mjs pins this exact path without
      // setting HOME/DURE_HOME, so it must never route through
      // cli/lib/skill-install.mjs (which would write a receipt into the
      // real ~/.dure in that test). A nameless install here still means the
      // single skill "dure" — that meaning only changes under --global,
      // below.
      const name = explicitName || "dure";
      const sourceName = name === "hebbian" ? "dure" : name;
      const srcSkill = join(src, sourceName, "SKILL.md");
      if (!existsSync(srcSkill)) {
        skillUsageError(`Bundled skill '${name}' was not found. List skills with: dure skills list`);
        return;
      }
      const base = join(process.cwd(), ".claude", "skills");
      const dstDir = join(base, name);
      mkdirSync(dstDir, { recursive: true });
      writeFileSync(join(dstDir, "SKILL.md"), readFileSync(srcSkill, "utf8"));
      process.stdout.write(
        `\x1b[32m✓\x1b[0m Installed skill '${name}': ${join(dstDir, "SKILL.md")}\n` +
          `  Claude Code agents running in this folder can discover it immediately.\n`,
      );
      return;
    }
    // --global: the receipted, multi-provider lifecycle. `dure skills
    // install dure --global` keeps this exact spelling — settings-page
    // dependency parsing (src/lib/agents/agentEnvironment.ts) compares it
    // verbatim — but now widens to every present provider instead of only
    // ~/.claude. A nameless `dure skills install --global` installs every
    // bundled skill: that is the literal fixCommand cmdEnvironmentDoctor
    // publishes for the whole dure-skills dependency, and the settings page
    // is about to put a button on it, so it must actually repair every
    // skill, not just one. (`--all` reaches here too: parseOpts consumes it
    // into opts.all before it ever lands in opts.rest, so `--all --global`
    // already has an empty rest[1] and takes the same path.)
    // The legacy `hebbian` -> `dure` alias above is deliberately NOT honoured
    // here. It installs bundle content under a different directory name, and
    // every receipted operation — status, update, remove — looks skills up by
    // their bundled name, so an aliased install would be invisible to all of
    // them forever. Rejecting it with the usual not-found error is the loud
    // failure; the alias survives only on the legacy cwd path, which keeps no
    // receipts and therefore does not care.
    const names = explicitName ? [explicitName] : shippedSkillNames(src);
    for (const name of names) {
      if (!existsSync(join(src, name, "SKILL.md"))) {
        skillUsageError(`Bundled skill '${name}' was not found. List skills with: dure skills list`);
        return;
      }
    }
    const resolved = resolveSkillProviders(opts);
    if (!resolved) return;
    const targets = new Map(providerTargets({}).map((target) => [target.provider, target]));
    let failed = false;
    for (const provider of resolved.providers) {
      // Implicit provider set (--provider all, the default): skip a provider
      // whose home does not exist rather than conjure one for a tool this
      // machine may never run. Checked via providerTargets, not by catching
      // installSkill's throw — its message is documented as brittle to match
      // on. One provider's outcome never aborts the loop for the other, and
      // neither does one name's — every (provider, name) pair below is tried
      // independently.
      if (!resolved.explicit && !targets.get(provider)?.present) {
        process.stdout.write(`  ${provider}: skipped (provider not present)\n`);
        continue;
      }
      for (const name of names) {
        try {
          const { target } = installSkill({ name, provider, createProviderHome: resolved.explicit });
          process.stdout.write(`\x1b[32m✓\x1b[0m Installed '${name}' for ${provider}: ${target}\n`);
        } catch (error) {
          failed = true;
          process.stderr.write(`  ${provider}: install '${name}' failed — ${skillErrorMessage(error)}\n`);
        }
      }
    }
    if (failed) process.exitCode = 1;
    return;
  }
  if (sub === "update") {
    const explicitName = opts.rest[1];
    if (!opts.all && !explicitName) {
      skillUsageError("Usage: dure skills update <name> | --all --global [--provider claude|codex|all]");
      return;
    }
    if (!opts.global) {
      skillUsageError("dure skills update requires --global. Receipts are stored per user, not per project.");
      return;
    }
    const bundled = shippedSkillNames(src);
    let names;
    if (opts.all) {
      names = bundled;
    } else {
      if (!bundled.includes(explicitName)) {
        skillUsageError(`Bundled skill '${explicitName}' was not found. List skills with: dure skills list`);
        return;
      }
      names = [explicitName];
    }
    const resolved = resolveSkillProviders(opts);
    if (!resolved) return;
    // The receipt store is keyed to the user's real home (appRootDirectory in
    // cli/lib/skill-install.mjs) and never follows a `home` argument, so
    // unlike install, update has no legacy cwd-scoped mode: a cwd-scoped
    // update would read and write a project-local file while reading and
    // writing the receipt for an unrelated global install of the same skill
    // name. --global is rejected above, before any of this runs, for exactly
    // that reason.
    const home = homedir();
    const inspection = inspectSkills({ home });
    const skippedProviders = new Set(inspection.skipped.map((entry) => entry.provider));
    let failed = false;
    for (const provider of resolved.providers) {
      if (skippedProviders.has(provider)) {
        process.stdout.write(`${provider}: skipped (provider not present)\n`);
        continue;
      }
      for (const name of names) {
        const entry = inspection.skills.find((skill) => skill.name === name && skill.provider === provider);
        if (!entry) continue;
        // Re-installs only outdated, modified and unmanaged; leaves current
        // untouched but still says so, so a second run visibly does nothing.
        // "missing" is deliberately not re-installed here — update refreshes
        // an existing install, it does not perform a first install (that is
        // what `dure skills install` is for).
        if (entry.state === "current") {
          process.stdout.write(`${name} (${provider}): already current\n`);
          continue;
        }
        if (entry.state === "missing") {
          process.stdout.write(`${name} (${provider}): not installed, skipped (use install)\n`);
          continue;
        }
        try {
          // createProviderHome is a no-op on this path: the loop above
          // already `continue`d past any provider in skippedProviders, so
          // every provider reaching this line already has a home that
          // exists. Passed through only for call-site consistency with
          // install's own call.
          installSkill({ name, provider, home, createProviderHome: resolved.explicit });
          process.stdout.write(`\x1b[32m✓\x1b[0m ${name} (${provider}): reinstalled (was ${entry.state})\n`);
        } catch (error) {
          failed = true;
          process.stderr.write(`${name} (${provider}): update failed — ${skillErrorMessage(error)}\n`);
        }
      }
    }
    if (failed) process.exitCode = 1;
    return;
  }
  if (sub === "remove") {
    const name = opts.rest[1];
    if (!name) {
      skillUsageError("Usage: dure skills remove <name> [--provider claude|codex|all]");
      return;
    }
    // No bundle-membership check: a skill later dropped from the bundle must
    // still be removable, unlike install/update which only ever write
    // bundled content.
    const resolved = resolveSkillProviders(opts);
    if (!resolved) return;
    let failed = false;
    for (const provider of resolved.providers) {
      try {
        removeSkill({ name, provider });
        process.stdout.write(`\x1b[32m✓\x1b[0m Removed '${name}' for ${provider}\n`);
      } catch (error) {
        failed = true;
        process.stderr.write(`${provider}: remove failed — ${skillErrorMessage(error)}\n`);
      }
    }
    if (failed) process.exitCode = 1;
    return;
  }
  process.stdout.write(
    "dure skills <get <name> [--json]|status [--json]|list|path|" +
      "install [name|--all] [--global] [--provider claude|codex|all]|" +
      "update <name|--all> --global [--provider claude|codex|all]|" +
      "remove <name> [--provider claude|codex|all]>\n",
  );
}

// ---------- computer-use (macOS, osascript 기반 경량 데스크톱 제어) ----------
// 접근성(손쉬운 사용) 권한 필요. 스크린샷은 화면 기록 권한 필요.

// macOS checks a session's privacy access against the Dure copy that started
// the session, which can differ from the app the user granted access to.
function permissionAttribution() {
  try {
    const descriptor = loadAppControlDescriptor(APP_CONTROL_DIR);
    const hint = permissionAttributionHint(inspectRuntimeIdentity({
      home: homedir(),
      appProcessId: Number.isSafeInteger(descriptor?.processId) ? descriptor.processId : null,
      sessionProcessId: process.pid,
      responsibleProcessId: readResponsibleProcessId(process.pid),
      processes: readProcessTable(),
    }));
    return hint ? `\n${hint}` : "";
  } catch {
    return "";
  }
}

function osa(script) {
  const r = spawnSync("osascript", ["-e", script], { encoding: "utf8", timeout: 15000 });
  if (r.status !== 0) fail((r.stderr || "osascript failed").trim() + "\n(Accessibility permission may be required: System Settings > Privacy & Security > Accessibility)" + permissionAttribution());
  return r.stdout.trim();
}

function esc(s) {
  return String(s).replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

async function cmdComputer(opts) {
  const { sub, app } = opts;
  switch (sub) {
    case "apps": {
      const out = osa(
        'tell application "System Events" to get name of (every process whose background only is false)',
      );
      process.stdout.write(out.split(", ").join("\n") + "\n");
      return;
    }
    case "state": {
      const front = osa('tell application "System Events" to get name of first process whose frontmost is true');
      let wins = "";
      try {
        wins = osa(
          `tell application "System Events" to tell process "${esc(app || front)}" to get name of every window`,
        );
      } catch (error) {
        if (error instanceof CommandExit) throw error;
      }
      process.stdout.write(`frontmost: ${front}\n` + (wins ? `windows(${app || front}): ${wins}\n` : ""));
      return;
    }
    case "activate":
    case "type":
    case "key": {
      const { runMacComputerInput } = await import("./lib/macos-computer-input.mjs");
      let receipt;
      try {
        receipt = runMacComputerInput(opts);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        if (!/permission/i.test(message)) throw error;
        fail(message + permissionAttribution());
      }
      const action = sub === "activate" ? "Activated" : `Dispatched ${receipt.focusMode} input to`;
      process.stdout.write(`${action} ${app ?? "app"} (PID ${receipt.pid})\n`);
      return;
    }
    case "menu": {
      const { menu, item } = opts;
      osa(
        `tell application "System Events" to tell process "${esc(app)}" to click menu item "${esc(item)}" of menu "${esc(menu)}" of menu bar 1`,
      );
      process.stdout.write(`\x1b[32m✓\x1b[0m ${app}: ${menu} > ${item}\n`);
      return;
    }
    case "screenshot": {
      const path = opts.path ?? join(APP_CONTROL_DIR, `screenshot-${nowMs()}.png`);
      // A literal path after -- must not become a screencapture option.
      const r = spawnSync("screencapture", ["-x", resolvePath(path)], { encoding: "utf8" });
      if (r.status !== 0) fail("screencapture failed (Screen Recording permission may be required)." + permissionAttribution());
      process.stdout.write(path + "\n");
      return;
    }
  }
}

// ---------- 진입점 ----------


async function cmdInstall(opts) {
  if (!opts.global || opts.rest.length !== 0) {
    fail("Usage: dure install --global [--json]");
  }
  try {
    const { promoteRunningDureCli } = await import(
      "./lib/dure-cli-promotion.mjs"
    );
    const receipt = promoteRunningDureCli(CLI_SCRIPT_PATH);
    process.stdout.write(
      opts.json
        ? `${JSON.stringify(receipt)}\n`
        : `Installed Dure CLI ${receipt.buildId}\n  command: ${receipt.command}\n`,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (opts.json) {
      process.stdout.write(
        `${JSON.stringify({
          schemaVersion: 1,
          error: { code: "dure_cli_install_failed", message },
        })}\n`,
      );
    } else {
      process.stderr.write(`Dure CLI install failed: ${message}\n`);
    }
    process.exitCode = 2;
  }
}

function parseWorkflowOpts(args) {
  const opts = { rest: [], json: false, backendSpecified: false, stdin: false };
  for (let index = 0; index < args.length; index++) {
    const argument = args[index];
    if (argument === "--json") {
      opts.json = true;
      continue;
    }
    if (argument === "--stdin") {
      if (opts.stdin) fail(WORKFLOW_HELP);
      opts.stdin = true;
      continue;
    }
    if (argument === "--backend") {
      const value = args[index + 1];
      if (opts.backendSpecified || value === undefined || value.startsWith("--")) {
        fail(WORKFLOW_HELP);
      }
      opts.backendSpecified = true;
      opts.backend = value;
      index += 1;
      continue;
    }
    const field =
      argument === "--task"
        ? "task"
        : argument === "--dispatch"
          ? "dispatch"
          : argument === "--generation"
            ? "generation"
            : argument === "--result"
              ? "result"
              : argument === "--summary"
                ? "summary"
                : argument === "--file"
                  ? "file"
                  : argument === "--instructions"
                    ? "instructions"
                    : argument === "--provider"
                      ? "provider"
                      : argument === "--idempotency-key"
                        ? "idempotencyKey"
                        : null;
    if (field) {
      const value = args[index + 1];
      if (opts[field] !== undefined || value === undefined || value.startsWith("--")) {
        fail(WORKFLOW_HELP);
      }
      opts[field] = value;
      index += 1;
      continue;
    }
    if (argument.startsWith("-")) fail(WORKFLOW_HELP);
    opts.rest.push(argument);
  }
  return opts;
}

const HELP = `dure — command-line control for Dure agents

Usage:
  dure ls                          List managed backend sessions and their liveness
  dure read <agent-or-session> [-f | --json] [-n N]
                                       Read screen (-f follow, -n visible lines)
                                       --workspace ID --deadline-ms N (default 2500, max 10000)
                                       backend read: --workspace ID --backend ID
  dure transcript <agent-or-id> [-n N | --all] [--backend ID] [--json]
                                       Copy-ready canonical conversation transcript
  dure send <name> <text...>       Send text and Enter (omit Enter with --no-enter)
  dure send <name> (--file PATH | --stdin) [--no-enter] [--json]
                                      Send exact UTF-8 text; JSON describes delivery, not task completion
                                      --idempotency-key applies to the running app broker path
                                      Uncertain app-independent delivery is not retried automatically
  dure notify <message...> [--json] Show the person a desktop notification from this agent
                                      Rate limited per sender; exit 1 when nothing was shown
  dure enter <name>                Send Enter to submit the current prompt
                                      Not guarded: an open question, approval or dialog takes it as an answer
  dure send-keys <name> <key...> [--json]
  dure send-keys <session-id> <key...> --workspace ID [--json]
                                      Semantic keys (C-c, Up, Enter); local managed terminals
  dure logs <name> [-n N]          Dump scrollback (default 2000 lines)
  dure attach <session-id> --workspace <workspace-id> [--backend ID]
                                      Attach to an exact managed Hmux session without the app
  dure tui [--backend ID | --all-backends]
                                      List agents across Spaces and attach from a terminal
  dure spawn preview (--project <id> | --path <path>) --provider <id> --name <name> --idempotency-key <key>
                                      Create or reuse a durable spawn plan without the app daemon
                                      Requires --no-worktree, --worktree NAME (as dure run) or --base-commit SHA --branch REF
                                      --account ACCOUNT_ID|default binds the plan to that account, as dure run does
                                      Records its parent as dure run does; --parent or --no-parent as there
                                      Dedicated checkouts support --setup-command COMMAND
  dure spawn apply --operation-id <id> --plan-token <token> --expected-sequence <n>
                                      Apply or resume the reviewed plan without the app
  dure spawn status (--operation-id <id> | --idempotency-key <key>) [--backend ID] [--json]
                                      Read a durable spawn receipt without the app daemon
  dure runs list|show|open|resume    Discover and recover durable Runs, including headless Runs
  dure runs move <name-or-id> --project ID
                                   Preview moving a stopped Codex conversation to another project
  dure runs switch-account <name-or-id> --account ACCOUNT_ID|default [--confirm-restart]
                                      Preview or apply a same-conversation account switch (Claude and Codex)
  dure run [--project <id> | --path <path>] [--provider <id>] [--backend ID] <prompt>
                                      Start a backend Run; path defaults to cwd, --space ID|NAME
                                      --worktree NAME selects a dedicated checkout; otherwise use the project root
                                      --setup-command runs in the same pane before the provider
                                      Uses the current Space when run inside a pane; headless otherwise
  dure spawn [run options] [prompt] Deprecated alias for the same Run path
  dure spawn --reuse --project <id|name> --name <name> [--agent <provider>]
                                      Reuse an existing Agent or successor without creating a provider
  dure schedule create --cron "M H D M W" [--timezone IANA] <prompt>
                                      Run durable schedules on the selected backend
                                      Project path defaults to cwd; same contract for local and SSH
  dure schedule <list|show|set|delete|runs> ...
                                      Inspect schedules, pause, resume, edit or delete them with a
                                      revision check, or read run history
  dure environment <recipes|create|list|suspend|resume|destroy> ...
                                      Manage per-worktree VM environments (Beta)
  dure wait <name> [--timeout S] [--json]   Observe the next Host-reported response end
  dure wait --operation-id ID [--json]    Wait for a run request, not its response
  dure wait --task ID --dispatch ID --generation N [--json]   Wait for delegated task completion
  dure hooks install [--global]    Install SessionStart hooks (also: uninstall/status)
  dure install --global            Install this app channel's immutable CLI for login shells
  dure doctor [--json]             Check agent dependencies, hooks and skills
  dure feedback [text...] [--kind bug|idea|other] [--contact <value>] [--json] [--yes]
                                      Send a report the same way the in-app dialog does
                                      Text from arguments, else stdin, else $EDITOR when interactive
                                      Confirms interactively unless --yes or the input is non-interactive
                                      Flags must come before the text; a later --word needs a literal -- first, or use stdin
  dure integration <install|status|update|uninstall> [--global --approve-global-config]
                                      Install, inspect, update or remove the shared orchestration client
                                      Identifies the current agent automatically; use --agent <name> outside a pane
  dure whoami [--json]              Print this agent's latest display name/identity
  dure claim [HOLDER] [--issue N] [--branch NAME] [--paths PATTERN...] [--check] [--json]
                                      Declare advisory work and report overlapping claims (Beta)
                                      --release drops a claim; see dure claim --help
  dure claims [--repo PATH | --all] [--json]
                                      List who claimed which issue, branch and paths
  dure resume --all [--dry-run] [--include-exited] [--backend ID] [--json]
                                      Restore every agent whose Host is gone, each into its own conversation
  dure hmux attach --name <name> [--space-id <id>]
                                      Find a named Hmux session and attach it to a pane in a Space
  dure hmux upgrade --name <name> --target-panel-id <pane> --confirm-restart
                                      Restart on the current Hmux build and update the existing pane
  dure hmux rehost --name <project/agent> [--backend ID] [--confirm-restart] [--json]
                                       Preview local recovery; confirmation wakes a dormant runtime or rehosts its native source
                                       Keeps the original folder; --project, --path and --cwd are unsupported
  dure hmux rehost --name <project/agent> [--target-panel-id <pane>] [--conversation-id <id> | --fresh] [--permission-mode <default|skip_permissions>] [--existing-session <session>] [--confirm-restart] [--json]
                                      Preview or apply a managed Agent rehost or permission-mode change
  dure hmux rehost status [<original-session-id> --workspace ID] --operation-id ID [--json]
                                       Read a local operation without running recovery or requiring the app
  dure hmux rehost start <original-session-id> --workspace ID --operation-id ID --confirm-restart [--json]
                                       Start or replay one local same-conversation rehost without the app
  dure hmux rehost retry [<original-session-id> --workspace ID] --operation-id ID --confirm-restart [--json]
                                       Resume only the journaled local operation; never create a fresh one
  dure hmux rehost publish <agent-id> --from-session <original-session-id> --workspace ID --operation-id ID [--backend ID] [--json]
                                       Publish native completion to the Agent binding without running recovery
  dure hmux rehost finish <agent-id> --from-session <original-session-id> --workspace ID --operation-id ID --confirm-restart [--backend ID] [--json]
                                       Wait on that local operation, then publish it once; never start another
  dure hmux convert --name <session> --target-panel-id <pane> --to <managed|standalone> [--agent-name <name>]
                                      Convert the Hmux session class using its exact conversation ID (preview by default)
  dure hmux stop --name <project/agent> [--target-panel-id <pane>] [--yes] [--json]
                                      Alias for stop; supports both legacy and backend-owned Agents
  dure stop <agent-name-or-id> [--target-panel-id <pane>] --yes [--json]
                                      Stop and remove an Agent and its panes; preserve workspace and history
  dure orchestration events-canary --session-file PATH [--backend ID] [--json]
                                      Read-only event observation for an existing exact session
  dure orchestration invoke <method> <body-json> [--backend ID] [--json]
                                      Call the same versioned API on local, SSH or hosted backends
  dure orchestration tool <tool-name> [<arguments-json>] [--provider claude|codex] [--json]
                                      Run a dure-orchestration MCP tool when the MCP server is unavailable
  dure workflow delegate --summary <text> (--file PATH | --stdin | --instructions <text>)
                                      Hand a task to a new worker; wait for its result with dure wait --task
  dure workflow done --task <id> --dispatch <id> --generation <n> [--result <text>]
                                      Complete work as the current exact Hmux worker session
  dure workflow show --task <id> --dispatch <id> --generation <n>
                                      Read an existing delegated-work receipt
  dure doctor migrate-home [--apply]
                                   Move ~/.hebbian to ~/.dure (preview by default).
                                   Refuses while a lock owner is active; after migration,
                                   the old path remains available through a compatibility symlink.
  dure skills get <name> [--json]  Read the guide bundled with this CLI; no running app required
  dure skills status [--json]      Show every bundled skill's install state per provider; always the user's real home
  dure skills install [name] [--global] [--provider claude|codex|all]
                                      Install a bundled skill; --global widens to ~/.claude and ~/.codex; omit the name with --global to install every bundled skill
  dure skills update <name|--all> --global [--provider claude|codex|all]
                                      Re-install outdated/modified/unmanaged skills in the user's real home; leaves current ones alone; --global is required (receipts are per user)
  dure skills remove <name> [--provider claude|codex|all]
                                      Remove an installed skill and its receipt; always the user's real home
  dure computer <sub> ...          Control the macOS desktop (osascript); see computer help
  dure github share <ssh-destination> --repo [HOST/]OWNER/REPO
                                      Share local gh issue reads with a Dure SSH terminal
  dure quick-commands <list|put|remove> ...
                                      Manage saved prompts through the connected app; never executes them
  dure client observe [--json]     Discover connected-client Spaces and pane IDs
  dure client space create [--name NAME] [--select] [--json]
                                      Create a Space in the background; --select selects it
  dure client space show <space-id> [--json]
                                      Select the exact Space in its owning window
  dure client pane <open|create|split|close|move|state|act> ...
                                      Manage panes in the connected Dure client
  dure client pane open file PATH (--space ID_OR_NAME | --space-id ID) [--json]
                                      Open a local document with the GUI file viewer
  dure client pane open file PATH --window [--json]
                                      Present a local image, video, document or report in one large window in front
  dure client pane close --space-id ID --exited [--yes] [--json]
                                      List a Space's panes whose session exited; --yes closes them
  dure client project add [PATH] [--space ID_OR_NAME | --space-id ID] [--host ID]
                                      Add a shared app working location; no pane or worktree creation
  dure client host add <SSH_CONFIG_ALIAS> [--name NAME] [--json]
  dure client host add --hostname HOST --user USER [--port PORT] [--identity-file PATH]
                                      Register an SSH host in the app; returns its ID for --host
  dure client workspace open <pane-id> --space-id ID [--target TARGET]
                                      Open the exact local workspace in an external app
  dure perf report [--projection terminal-input] [--json]
  dure perf summary [--json]       One-shot input latency and frame-wait summary
  dure sessions list [--backend ID] [--json]
                                      Query local or remote sessions with bounded reads, without the app daemon
  dure sessions show <id> [--workspace ID] [--json]
                                      Inspect the exact session runtime and its Agent/pane projection
  dure inspect <id> [--workspace ID] [--backend ID] [--json]
                                      Alias for sessions show; same read-only receipt
  dure projects list [--backend ID] [--json]
                                      List backend project identities without the app daemon
  dure projects show <id> [--backend ID] [--json]
                                      Read the exact project authority used by daemonless spawn
  dure projects register <id> [--path PATH] [--name NAME] [--backend ID] [--json]
                                      Register cwd or the specified path on the selected backend
  dure recovery <get|put|status|observe> [--backend ID] [--json]
                                      Discover registered accounts or configure automatic account recovery
  dure accounts register <provider> --dir NAME [--backend ID] [--json]
                                      Register a provider login already signed in on the backend host
  dure provider-defaults <get|set> [provider mode] [--backend ID] [--json]
                                      Read or change provider permission defaults on the selected backend
  dure providers capabilities [--json]
                                      Read-only bundled provider declarations; no runtime probe
  dure runtime get <agent-id> [--backend ID] [--json]
  dure runtime switch <agent-id> chat|terminal [--backend ID] [--json]
  dure spaces list [--backend ID] [--json]
                                      List client-local Spaces and pane counts without the app
  dure spaces show <id-or-name> [--backend ID] [--json]
                                      Inspect each pane's exact session generation and liveness
  dure sessions recent [--json]    List recent provider-native sessions (requires the app)
  dure workspace import preview    Preview the desktop/pane plan and its exact token
  dure workspace import status     Read the import journal and receipt status
  dure workspace import apply --plan-token TOKEN --yes
                                      Create desktops and panes from the reviewed plan
  dure version [--json]            Print CLI package and build identity
  dure jev evaluate <request.json|-> [--json]
                                      Evaluate typed questions with TypeSafe Jev
  dure backend status [--json] [--timeout-ms N] [--probe-budget-ms N]
                                      Read backend/Hmux status independently of the app
  dure backend health [--json] [--timeout-ms N] [--probe-budget-ms N]
                                      Status JSON; exit 0 ready, 1 degraded, 2 failure
  dure backend reconcile [--backend ID] [--json]
                                      Connect to a compatible owner; recover an unavailable local service
  dure backend activate [--backend ID] [--json]
                                      Activate this verified bundle through the managed replacement transaction
  dure server <status|health> ...  Compatibility alias for backend
  dure orch status [--json] [--repo PATH] [--backend ID] [--timeout-ms N] [--cache-ms N]
                                      Read combined CI and host status independently of the app
  dure orch health [--json] [--repo PATH] [--backend ID] [--timeout-ms N] [--cache-ms N]
                                      Exit 0 healthy, 1 degraded, 2 unknown
  dure diagnostics [--json] [--check] [--require app,hmux,path,cli]
                                      Check CLI/app compatibility; show channel and session-preserving recovery
                                      Live backend/session health requires the reported read-only checks
  dure profiles <list|show|resolve|test> [ID] [--backend ID] [--json]
                                      Inspect, select and test backend profiles independently of the app
  dure profiles add <ID> --host <APP_SSH_HOST_ID> [--json]
                                      Pin a Dure backend already running on a registered app SSH host; installs nothing

<name> is an agent name, project/name to disambiguate, or a session ID.
Deprecated compatibility aliases: hebbian-ade, hebbian-ide (same executable)
Legacy control/client display projection: ~/.dure/agents.json (written by the app)`;

const READ_HELP = `dure read — observe a terminal screen

Usage:
  dure read <agent-or-session> [-n N] [--workspace ID] [--deadline-ms N] [--json]
  dure read <session-id> --workspace ID --backend ID [-n N] [--json]
  dure read <agent-or-session> --follow [-n N]

--json returns one snapshot with lines (an array of strings) and sequenceThrough.
Local reads preserve Hmux's receipt (ok, sessionName, sequenceThrough, lines), and
current Hmux adds the screen's rows, columns and alternateScreen.
sessionName is null for an unnamed managed session; this does not indicate a read failure.
A blank screen prints nothing on stdout and a note on stderr. Full-screen agents such
as Codex can draw nothing while their pane is very short.
Backend reads return the dure.sessions.read envelope, including exact sessionId and workspaceId.
--follow redraws text and cannot be combined with --json.
Reads do not send input, start a session or change focus. Use --workspace to disambiguate exact session IDs.`;

const TRANSCRIPT_HELP = `dure transcript — copy-ready canonical conversation transcript

Usage:
  dure transcript <agent-or-id> [-n N | --all] [--workspace ID] [--backend ID] [--json]

Options:
  -n N              Show the last N messages (default 20)
  --all             Show the complete conversation history
  --workspace ID    Select an agent by workspace ID when multiple agents share the same name
  --backend ID      Use a specific backend profile
  --json            Output structured JSON instead of formatted text

The transcript includes conversation turns, agent responses, and tool calls.
--workspace helps disambiguate when multiple alive sessions use the same agent name.
Backend transcripts use the agent's backend profile unless --backend is specified.`;

const WORKFLOW_HELP = `dure workflow — delegated workflow control

Usage:
  dure workflow delegate --summary <text> (--file PATH | --stdin | --instructions <text>)
      [--provider ID] [--idempotency-key KEY] [--json]
  dure workflow done --task <id> --dispatch <id> --generation <n> [--result <text>] [--json]
  dure workflow show --task <id> --dispatch <id> --generation <n> [--backend ID] [--json]

delegate starts one new worker for the Agent this command runs in, the same as the
app's Delegate task action. Run it from a managed local Agent Session the app lists.
The worker starts in that Agent's workspace with its permission mode, receives the
summary and up to 16 KiB of instructions, and finishes with 'dure workflow done'.
--provider defaults to the calling Agent's provider. delegate prints the task,
dispatch and generation for 'dure wait --task' and 'show'. After an uncertain
outcome, rerun the same command with the printed --idempotency-key; a new key
starts another worker.
done resolves the exact generation of the current managed Hmux worker Session and completes it.
--result records up to 16 KiB of result text in the same canonical receipt.
show reads existing receipts without inferring Hmux Session state.
done and show accept no Session or provider identities as flags.`;

const WHOAMI_HELP = `dure whoami — print the current agent's latest IDE identity

Usage:
  dure whoami              Print only the latest display name
  dure whoami --json       Print display name and stable identity fields
  dure whoami --agent NAME Resolve an agent explicitly when run outside its pane
  dure whoami --json --strict-session ID
                           Require one unique local registry session and stable ID

The command identifies the current agent by HMUX_SESSION_ID (or the legacy
HEBBIAN_SESSION), then reads the latest Dure registry. A missing or ambiguous
session owner fails; it never substitutes an agent from the working directory.
Outside a session, --agent, a unique legacy name or the unique nearest worktree
can identify an agent. JSON includes source: session, strict_session,
explicit_agent, legacy_agent or worktree. Renaming changes only the
display name. It does not move the worktree, rename the branch, restart the
provider, or change the session ID. HMUX_SESSION_NAME remains the launch-time
value because a running process environment cannot be rewritten.`;

const LOGS_HELP = `dure logs — dump an agent's terminal scrollback

Usage:
  dure logs <name> [-n N]

Use an agent name or project/name from the selected app registry.
The default limit is 2000 lines. For backend Session IDs and JSON snapshots,
use dure read <session-id> --workspace <workspace-id> --json instead.`;

const DIAGNOSTICS_HELP = `dure diagnostics — inspect the selected CLI and app channel

Usage:
  dure diagnostics [--json]
  dure diagnostics --check [--require app,hmux,path,cli] [--json]

The default check requires app,hmux,path. Add cli to require a known CLI package
at least as new as the running app. CLI freshness and the app's frontend/backend
compatibility are separate observations. No provider or app is restarted.
Desktop WebView warnings/errors appear as bounded redacted evidence in
app.webviewDiagnostics; --json includes all retained rows. Older apps report unavailable.
The hub section reads the local hub's run records without contacting it: current
uptime, why it was launched, and how the previous hub ended (shutdown, signal,
error, panic, or ended without an exit record).
Without --check, diagnostic findings do not change the exit status.`;

/** 유지보수 커맨드 — 레지스트리 불필요(앱이 안 돌았어도 동작해야 한다). */
async function cmdDoctor(opts) {
  if (!opts.rest[0]) {
    // 인자 없음 = 에이전트 환경 의존성 점검(훅·스킬). migrate-home은 유지.
    await cmdEnvironmentDoctor(opts);
    return;
  }
  if (opts.rest[0] !== "migrate-home") {
    fail("Usage: dure doctor [--json] | dure doctor migrate-home [--apply]");
  }
  const { migrateHome } = await import("./lib/migrate-home.mjs");
  const outcome = migrateHome(homedir(), { apply: Boolean(opts.apply) });
  for (const line of outcome.log) process.stdout.write(line + "\n");
  if (outcome.applied) {
    process.stdout.write("\x1b[32m✓\x1b[0m Migration complete. Restart the app and agents to use the new paths.\n");
  }
}

const PROFILES_ADD_USAGE = "dure profiles add <ID> --host <APP_SSH_HOST_ID> [--json]";
const PROFILES_USAGE = `dure profiles <list|show|resolve|test> [ID] [--backend ID] [--json]\n       ${PROFILES_ADD_USAGE}`;

/** Unlike the read actions below, this reads the host from the connected app. */
async function cmdProfilesAdd(opts) {
  const {
    addSshBackendProfile,
    backendProfileAddErrorReport,
    formatBackendProfileAddReport,
    lookupAppSshHost,
    parseBackendProfileAddArguments,
  } = await import("./lib/backend-profile-add.mjs");
  const { loadBackendProfilesWithDefault } = await import("./lib/local-backend.mjs");
  const request = parseBackendProfileAddArguments(opts.rest.slice(1));
  if (!request || opts.backendSpecified) fail(`Usage: ${PROFILES_ADD_USAGE}`);
  try {
    const report = await addSshBackendProfile(request, {
      loadCatalog: () =>
        loadBackendProfilesWithDefault({
          bootstrapMissing: true,
          cliScriptPath: CLI_SCRIPT_PATH,
        }),
      lookupHost: (hostId) => lookupAppSshHost(hostId, { descriptor: loadServer() }),
    });
    process.stdout.write(
      `${opts.json ? JSON.stringify(report) : formatBackendProfileAddReport(report)}\n`,
    );
  } catch (error) {
    const report = backendProfileAddErrorReport(error);
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(report)}\n`);
    } else {
      process.stderr.write(
        `\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`,
      );
    }
    process.exitCode = 2;
  }
}

/** backend profile 조회 — 앱 레지스트리나 app daemon이 없어도 동작한다. */
async function cmdProfiles(opts) {
  const {
    backendProfilesErrorReport,
    formatBackendProfilesReport,
    loadBackendProfiles,
    projectBackendProfile,
    selectBackendProfile,
  } = await import("./lib/backend-profiles.mjs");
  const { loadBackendProfilesWithDefault, localBackendErrorReport } =
    await import("./lib/local-backend.mjs");
  const [action, profileId] = opts.rest;
  if (
    !action ||
    action === "help" ||
    action === "-h" ||
    action === "--help"
  ) {
    process.stdout.write(`${PROFILES_USAGE}\n`);
    return;
  }
  if (action === "add") return await cmdProfilesAdd(opts);
  if (!new Set(["list", "show", "resolve", "test"]).has(action)) {
    fail(`Usage: ${PROFILES_USAGE}`);
  }
  if (action === "show" && !profileId) {
    fail("Usage: dure profiles show <ID> [--json]");
  }
  if (opts.rest.length > (new Set(["show", "test"]).has(action) ? 2 : 1)) {
    fail("Too many backend profile arguments.");
  }
  if (opts.backendSpecified && !new Set(["resolve", "test"]).has(action)) {
    fail("--backend is only supported by dure profiles resolve/test.");
  }
  if (action === "test" && profileId && opts.backendSpecified) {
    fail("dure profiles test cannot use ID and --backend together.");
  }
  let selectedProfile;
  let testHelpers;
  try {
    const catalog =
      action === "test"
        ? loadBackendProfiles({ environment: process.env })
        : await loadBackendProfilesWithDefault({
            bootstrapMissing: action === "list" || action === "resolve",
            cliScriptPath: CLI_SCRIPT_PATH,
          });
    let report;
    if (action === "list") {
      report = {
        schemaVersion: 1,
        apiVersion: "dure.backend-profiles/v1",
        kind: "dure.backend_profiles.list",
        profiles: catalog.profiles.map(projectBackendProfile),
      };
    } else {
      const selection = selectBackendProfile(catalog, {
        explicitId:
          action === "show"
            ? profileId
            : action === "test" && profileId
              ? profileId
              : opts.backendSpecified
              ? (opts.backend ?? "")
              : undefined,
        environment: process.env,
      });
      selectedProfile = selection.profile;
      if (action === "test") {
        testHelpers = await import("./lib/backend-profile-preflight.mjs");
        report = await testHelpers.testBackendProfile(selection);
      } else {
        report = {
          schemaVersion: 1,
          apiVersion: "dure.backend-profiles/v1",
          kind:
            action === "show"
              ? "dure.backend_profiles.show"
              : "dure.backend_profiles.resolve",
          selection: {
            source: selection.source,
            id: selection.profile.id,
          },
          profile: projectBackendProfile(selection.profile),
        };
      }
    }
    process.stdout.write(
      (opts.json
        ? JSON.stringify(report)
        : action === "test"
          ? testHelpers.formatBackendProfileTestReport(report)
          : formatBackendProfilesReport(report)) +
        "\n",
    );
  } catch (error) {
    const report =
      action === "test" && selectedProfile && testHelpers
        ? testHelpers.backendProfileTestErrorReport(error, selectedProfile)
        : error?.name === "LocalBackendError"
        ? localBackendErrorReport(error)
        : backendProfilesErrorReport(error);
    if (opts.json) {
      process.stdout.write(JSON.stringify(report) + "\n");
    } else {
      process.stderr.write(
        `\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`,
      );
    }
    process.exitCode = 2;
  }
}

async function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const optionEnd = rest.indexOf("--");
  if ((cmd === "help" && rest[0] === "read") || (cmd === "read" && (optionEnd < 0 ? rest : rest.slice(0, optionEnd)).some((arg) => arg === "--help" || arg === "-h"))) {
    process.stdout.write(`${READ_HELP}\n`);
    return;
  }
  if ((cmd === "help" && rest[0] === "transcript") || (cmd === "transcript" && (optionEnd < 0 ? rest : rest.slice(0, optionEnd)).some((arg) => arg === "--help" || arg === "-h"))) {
    process.stdout.write(`${TRANSCRIPT_HELP}\n`);
    return;
  }
  if (cmd === "help" && rest[0] === "client") return cmdClient(["--help"]);
  if (cmd === "help" && rest[0] === "feedback") {
    // Offline, registry-free, like `dure feedback --help` below.
    const { FEEDBACK_HELP } = await import("./lib/feedback-command.mjs");
    process.stdout.write(`${FEEDBACK_HELP}\n`);
    return;
  }
  if (
    (cmd === "help" && rest[0] === "tui") ||
    (cmd === "tui" &&
      (optionEnd < 0 ? rest : rest.slice(0, optionEnd)).some((arg) => arg === "--help" || arg === "-h"))
  ) {
    const { TUI_HELP } = await import("./lib/session-tui.mjs");
    process.stdout.write(TUI_HELP);
    return;
  }
  const sessionCommands = ["ls", "list", "inspect", "sessions"];
  if (
    (cmd === "help" && rest[0] === "projects") ||
    (cmd === "projects" &&
      (optionEnd < 0 ? rest : rest.slice(0, optionEnd)).some((arg) => arg === "--help" || arg === "-h"))
  ) {
    process.stdout.write(PROJECTS_HELP);
    return;
  }
  if (
    (cmd === "help" && sessionCommands.includes(rest[0])) ||
    (sessionCommands.includes(cmd) &&
      (optionEnd < 0 ? rest : rest.slice(0, optionEnd)).some((arg) => arg === "--help" || arg === "-h"))
  ) {
    process.stdout.write(SESSION_QUERY_HELP);
    return;
  }
  if (cmd === "computer" || (cmd === "help" && rest[0] === "computer")) {
    const { COMPUTER_HELP, parseComputerArgs } = await import("./lib/computer-options.mjs");
    try {
      const options = parseComputerArgs(cmd === "help" ? ["--help"] : rest);
      if (options.sub === "help") process.stdout.write(`${COMPUTER_HELP}\n`);
      else await cmdComputer(options);
    } catch (error) {
      if (error instanceof CommandExit) throw error;
      fail(error.message);
    }
    return;
  }
  if (cmd === "jev" || (cmd === "help" && rest[0] === "jev")) {
    const { runJevCommand } = await import("./lib/jev-command.mjs");
    process.exitCode = await runJevCommand(cmd === "help" ? ["--help"] : rest);
    return;
  }
  if (cmd === "environment" || (cmd === "help" && rest[0] === "environment")) {
    const { runEnvironmentCommand } = await import("./lib/environment-command.mjs");
    try {
      process.exitCode = await runEnvironmentCommand(cmd === "help" ? ["--help"] : rest, { resolveBackend: backendProfileQueryContext }) ? 0 : 2;
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      process.exitCode = 2;
    }
    return;
  }
  if (cmd === "recovery" || (cmd === "help" && rest[0] === "recovery")) {
    const { runRecoveryCommand } = await import("./lib/recovery-command.mjs");
    try {
      process.exitCode = await runRecoveryCommand(cmd === "help" ? ["--help"] : rest, { resolveBackend: backendProfileQueryContext }) ? 0 : 2;
    } catch (error) {
      fail(error.message);
    }
    return;
  }
  if (cmd === "accounts" || (cmd === "help" && rest[0] === "accounts")) {
    const { runAccountsCommand } = await import("./lib/accounts-command.mjs");
    try {
      process.exitCode = await runAccountsCommand(cmd === "help" ? ["--help"] : rest, { resolveBackend: backendProfileQueryContext }) ? 0 : 2;
    } catch (error) {
      fail(error.message);
    }
    return;
  }
  if (cmd === "goal" || (cmd === "help" && rest[0] === "goal")) {
    const { runGoalCommand } = await import("./lib/goal-command.mjs");
    try {
      process.exitCode = await runGoalCommand(cmd === "help" ? ["--help"] : rest, { resolveBackend: backendProfileQueryContext }) ? 0 : 2;
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      process.exitCode = 2;
    }
    return;
  }
  if (cmd === "claim" || cmd === "claims" || (cmd === "help" && (rest[0] === "claim" || rest[0] === "claims"))) {
    const { runClaimCommand } = await import("./lib/claim-command.mjs");
    try {
      process.exitCode = await runClaimCommand(cmd === "help" ? rest[0] : cmd, cmd === "help" ? ["--help"] : rest, { resolveBackend: backendProfileQueryContext });
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      process.exitCode = 2;
    }
    return;
  }
  if (cmd === "slack" || (cmd === "help" && rest[0] === "slack")) {
    const { runSlackCommand } = await import("./lib/slack-command.mjs");
    try {
      await runSlackCommand(cmd === "help" ? ["--help"] : rest, {
        resolveBackend: backendProfileQueryContext,
        presentRun: async ({ message: _message, ...run }) => {
          const { presentAgentRunRuntime } = await import("./lib/run-presentation.mjs");
          return presentAgentRunRuntime({ ...run, target: { state: "background", windowLabel: "main" }, descriptor: loadServer() });
        },
      });
    } catch {
      process.stderr.write("Slack connector could not start or continue. Check the local configuration, backend and Slack app connection.\n");
      process.exitCode = 2;
    }
    return;
  }
  if (cmd === "github" || (cmd === "help" && rest[0] === "github")) {
    const { runGithubShareCommand } = await import("./lib/github-share-command.mjs");
    return runGithubShareCommand(cmd === "help" ? ["--help"] : rest);
  }
  if (cmd === "browser" || (cmd === "help" && rest[0] === "browser")) {
    const { BROWSER_HELP, collectBrowserCommand } = await import("./lib/browser-command.mjs");
    const separator = rest.indexOf("--");
    const options = separator < 0 ? rest : rest.slice(0, separator);
    if (cmd === "help" || rest.length === 0 || options.includes("--help") || options.includes("-h")) {
      process.stdout.write(`${BROWSER_HELP}\n`);
      return;
    }
    const report = await collectBrowserCommand({ args: rest, resolveBackend: backendProfileQueryContext, sourceEnvironment: process.env });
    process.stdout.write(`${JSON.stringify(report)}\n`);
    process.exitCode = report.ok ? 0 : 2;
    return;
  }
  if (cmd === "quick-commands" || (cmd === "help" && rest[0] === "quick-commands")) {
    const { runQuickCommands } = await import("./lib/quick-commands.mjs");
    try {
      process.stdout.write(`${await runQuickCommands(cmd === "help" ? ["--help"] : rest, loadServer)}\n`);
    } catch (error) {
      fail(error instanceof Error ? error.message : String(error));
    }
    return;
  }
  if (cmd === "providers" || (cmd === "help" && rest[0] === "providers")) {
    const { runProviderCapabilitiesCommand } = await import("./lib/provider-capabilities.mjs");
    return runProviderCapabilitiesCommand(cmd === "help" ? ["--help"] : rest, CLI_SCRIPT_PATH);
  }
  if (cmd === "runs" || (cmd === "help" && rest[0] === "runs")) {
    const { RUNS_HELP, parseRunsOptions, collectRunsCommand, formatRunsCommand, runsCommandExitCode } = await import("./lib/runs-command.mjs");
    if (cmd === "help" || rest.length === 0 || rest.some((arg) => arg === "--help" || arg === "-h")) {
      process.stdout.write(`${RUNS_HELP}\n`);
      return;
    }
    let opts;
    try { opts = parseRunsOptions(rest); } catch (error) {
      writeCliActionError(error, { json: rest.includes("--json") }, "dure.runs/v1", "dure.runs.error", "runs_request_invalid");
      return;
    }
    const { loadSessionClientProjection } = await import("./lib/client-registry.mjs");
    const { resolveRunPresentationTarget } = await import("./lib/run-presentation.mjs");
    const loadRegistry = () => loadSessionClientProjection({ registryPath: REG, clientId: sessionQueryClientId() });
    const report = await collectRunsCommand({ opts,
      resolveBackend: () => backendProfileQueryContext(opts), descriptor: loadServer, command: hmuxCommand(),
      resolveTarget: (spaceSelector) => resolveRunPresentationTarget({ spaceSelector, registry: loadRegistry() }),
      loadRegistry,
    });
    process.stdout.write(`${opts.json ? JSON.stringify(report) : formatRunsCommand(report)}\n`);
    process.exitCode = runsCommandExitCode(report);
    return;
  }
  if (cmd === "resume" || (cmd === "help" && rest[0] === "resume")) {
    const { RESUME_HELP, parseResumeOptions, collectResumeAll, formatResumeAll } = await import("./lib/resume-all-command.mjs");
    if (cmd === "help" || rest.length === 0 || rest.some((arg) => arg === "--help" || arg === "-h")) {
      process.stdout.write(`${RESUME_HELP}\n`);
      return;
    }
    let opts;
    try { opts = parseResumeOptions(rest); } catch (error) {
      writeCliActionError(error, { json: rest.includes("--json") }, "dure.resume/v1", "dure.resume.error", "resume_request_invalid");
      return;
    }
    const { loadSessionClientProjection } = await import("./lib/client-registry.mjs");
    const report = await collectResumeAll({ opts, command: hmuxCommand(),
      resolveBackend: () => backendProfileQueryContext(opts),
      loadRegistry: () => loadSessionClientProjection({ registryPath: REG, clientId: sessionQueryClientId() }),
    });
    process.stdout.write(`${opts.json ? JSON.stringify(report) : formatResumeAll(report)}\n`);
    process.exitCode = report.ok ? 0 : 2;
    return;
  }
  if (cmd === "runtime" || (cmd === "help" && rest[0] === "runtime")) {
    const { RUNTIME_HELP, collectAgentRuntimeCommand, formatAgentRuntimeCommand } =
      await import("./lib/agent-runtime-command.mjs");
    if (cmd === "help" || rest.length === 0 || rest.some((arg) => arg === "--help" || arg === "-h")) {
      process.stdout.write(`${RUNTIME_HELP}\n`);
      return;
    }
    const opts = parseOpts(rest);
    try { assertNoConversationProjectOptions(opts); } catch (error) {
      writeCliActionError(error, opts, "dure.agent-runtime/v1", "dure.agent_runtime.error");
      return;
    }
    const report = await collectAgentRuntimeCommand({
      args: opts.rest,
      resolveBackend: () => backendProfileQueryContext(opts),
      observeNativeTarget: async (receipt) => (await import("./lib/managed-rehost-source-host.mjs"))
        .nativeTargetExited({ receipt, command: hmuxCommand() }),
      requestId: opts.idempotencyKey,
      operationId: opts.operationId,
      conversationId: opts.conversationId,
      account: opts.account,
      expectedOperationId: opts.expectedOperationId,
      credentialGeneration: opts.credentialGeneration,
      ...(opts.expectedRevision === undefined ? {} : { expectedRevision: Number(opts.expectedRevision) }),
      ...(opts.deadlineMs === undefined ? {} : { deadlineMs: Number(opts.deadlineMs) }),
    });
    process.stdout.write(`${opts.json ? JSON.stringify(report) : formatAgentRuntimeCommand(report)}\n`);
    process.exitCode = report.ok ? 0 : 2;
    return;
  }
  if (cmd === "send-keys" || (cmd === "help" && rest[0] === "send-keys")) {
    const { runSendKeysCommand } = await import("./lib/send-keys-command.mjs");
    return await runSendKeysCommand(cmd === "help" ? ["--help"] : rest, {
      loadRegistry: loadRegistryOptional, hmuxCommand, channel: APP_CHANNEL,
    });
  }
  if (cmd === "wait" || (cmd === "help" && rest[0] === "wait")) {
    const { runWaitCommand } = await import("./lib/wait-command.mjs");
    const { loadSessionClientProjection } = await import("./lib/client-registry.mjs");
    const interruption = captureInterruption();
    try {
      process.exitCode = await runWaitCommand(cmd === "help" ? ["--help"] : rest, {
        hmuxCommand: hmuxCommand(), signal: interruption.signal,
        resolveContext: async (options) => {
          if (options.subject === "response") return sessionQueryContext(options, loadSessionClientProjection);
          if (options.subject !== "children") return { backend: await backendProfileQueryContext(options) };
          // Children are listed from the backend's Run records; their Sessions
          // are read the way a single response wait reads one.
          const context = await sessionQueryContext(options, loadSessionClientProjection);
          return { ...context, sessionBackend: context.backend, backend: context.backend ?? await backendProfileQueryContext(options) };
        },
      });
    } finally {
      interruption.dispose();
    }
    return;
  }
  if (cmd === "notify" || (cmd === "help" && rest[0] === "notify")) {
    const { runNotifyCommand } = await import("./lib/notify-command.mjs");
    process.exitCode = await runNotifyCommand(cmd === "help" ? ["--help"] : rest, { loadDescriptor: loadServer });
    return;
  }
  if (cmd === "send" || (cmd === "help" && rest[0] === "send")) {
    const { runSendCommand } = await import("./lib/send-command.mjs");
    return await runSendCommand(cmd === "help" ? ["--help"] : rest, {
      parseOptions: parseOpts,
      loadRegistry: () => loadRegistryOptional() ?? { agents: [] },
      resolveAgent: resolveReadTarget,
      send: sendText,
      sendExactSession,
      findSuccessor: findAgentSessionSuccessor,
      sendTracked: async (agent, text, opts) => {
        const { sendTrackedMessage } = await import("./lib/tracked-message.mjs");
        const binding = typeof agent === "string" ? null : agent.runtimeBinding;
        const backend = await sendTargetBackend(agent);
        return sendTrackedMessage({ sessionId: typeof agent === "string" ? agent : binding?.sessionId, workspaceId: opts.workspace ?? binding?.workspaceId }, text, { backend, hmuxCommand: hmuxCommand(), title: opts.messageTitle });
      },
      sendDelivery: async (agent) => {
        const [{ sendTargetDelivery }, { performBackendProfileRequest }] = await Promise.all([
          import("./lib/send-delivery.mjs"), import("./lib/backend-transport.mjs")]);
        return sendTargetDelivery({ target: agent, backend: await sendTargetBackend(agent),
          requestBackend: performBackendProfileRequest });
      },
      fail,
    });
  }
  if ((cmd === "help" && rest[0] === "logs") ||
      (cmd === "logs" && rest.some((arg) => arg === "--help" || arg === "-h"))) {
    process.stdout.write(`${LOGS_HELP}\n`);
    return;
  }
  if ((cmd === "help" && rest[0] === "diagnostics") ||
      (cmd === "diagnostics" && rest.some((arg) => arg === "--help" || arg === "-h"))) {
    process.stdout.write(`${DIAGNOSTICS_HELP}\n`);
    return;
  }
  if (cmd === "help" && rest[0] === "whoami") {
    process.stdout.write(WHOAMI_HELP + "\n");
    return;
  }
  if (cmd === "help" && rest[0] === "workflow") {
    process.stdout.write(WORKFLOW_HELP + "\n");
    return;
  }
  if (!cmd || cmd === "help" || cmd === "-h" || cmd === "--help") {
    process.stdout.write(HELP + "\n");
    return;
  }
  if (
    (cmd === "run" ||
      (cmd === "spawn" &&
        !["preview", "apply", "status"].includes(rest[0]))) &&
    rest.some((argument) => argument === "--help" || argument === "-h")
  ) {
    process.stdout.write(`${RUN_HELP}\n`);
    return;
  }
  if (
    (cmd === "checkpoint" || cmd === "comment") &&
    !rest.includes("--hook-json")
  ) {
    // Retired 2026-08-27. Exit 0 so agents mid-flight on older hook
    // instructions never see a failure; humans get one stderr line. Hook
    // invocations fall through to the JSON no-op below — Gemini requires
    // parseable stdout.
    process.stderr.write(
      "dure checkpoint has been retired. Dure attention indicators now provide status.\n",
    );
    return;
  }
  if ((cmd === "orch" || cmd === "orchestration") && rest[0] === "events-canary") {
    const { runEventCanaryCommand } = await import("./lib/orchestration-event-canary.mjs");
    process.exitCode = await runEventCanaryCommand(rest.slice(1), CLI_SCRIPT_PATH);
    return;
  }
  if (cmd === "client") return await cmdClient(rest);
  if (cmd === "stop" || (cmd === "hmux" && rest[0] === "stop")) {
    const { AGENT_STOP_HELP, parseAgentStopCommand } = await import("./lib/agent-stop-command.mjs");
    let stopOptions;
    try {
      stopOptions = parseAgentStopCommand(cmd === "stop" ? rest : rest.slice(1));
    } catch (error) {
      fail(error.message);
    }
    if (stopOptions.help) {
      process.stdout.write(`${AGENT_STOP_HELP}\n`);
      return;
    }
    return await cmdHmux("stop", stopOptions);
  }
  let opts;
  opts = cmd === "workflow" ? parseWorkflowOpts(rest) : parseOpts(rest);
  if (
    cmd === "whoami" &&
    (opts.rest[0] === "help" || opts.rest[0] === "-h" || opts.rest[0] === "--help")
  ) {
    process.stdout.write(WHOAMI_HELP + "\n");
    return;
  }
  // 레지스트리(앱이 기록)가 필요 없는 명령 — 앱이 한 번도 안 돌았어도 동작
  if (cmd === "version" || cmd === "--version") return cmdVersion(opts);
  if (cmd === "backend" || cmd === "server") {
    return await cmdBackend(opts.rest[0], opts);
  }
  if (
    (cmd === "orch" || cmd === "orchestration") &&
    (opts.rest[0] === "status" || opts.rest[0] === "health")
  ) {
    return cmdOrchestrationStatus(opts.rest[0], opts);
  }
  if (
    (cmd === "orch" || cmd === "orchestration") &&
    opts.rest[0] === "invoke"
  ) {
    return await cmdOrchestrationInvoke(opts);
  }
  if (
    (cmd === "orch" || cmd === "orchestration") &&
    opts.rest[0] === "tool"
  ) {
    return await cmdOrchestrationTool(opts);
  }
  if (cmd === "orch" || cmd === "orchestration") {
    return cmdOrch(opts.rest[0]);
  }
  if (cmd === "diagnostics") return await cmdDiagnostics(opts);
  if (cmd === "profiles") return await cmdProfiles(opts);
  if (cmd === "integration") return await cmdIntegration(opts.rest[0], opts);
  if (cmd === "skills") return cmdSkills(null, opts.rest[0], opts);
  if (cmd === "hmux") return await cmdHmux(opts.rest[0], opts);
  if (cmd === "perf") return await cmdPerf(opts.rest[0], opts);
  if (cmd === "ls" || cmd === "list") return await cmdLs(opts);
  if (cmd === "sessions") return await cmdSessions(opts.rest[0], opts);
  if (cmd === "inspect") {
    return await cmdSessions("show", { ...opts, rest: ["show", ...opts.rest] });
  }
  if (cmd === "projects") return await cmdProjects(opts.rest[0], opts);
  if (cmd === "schedule" || cmd === "schedules") {
    return await cmdSchedule(opts.rest[0], opts);
  }
  if (cmd === "auto" || cmd === "automations") {
    fail(
      "dure auto has been retired. Use dure schedule instead of file-based automations.json.",
    );
  }
  if (cmd === "provider-defaults") {
    return await cmdProviderLaunchDefaults(opts.rest[0], opts);
  }
  if (cmd === "run") return await cmdRun(opts);
  if (
    cmd === "spawn" &&
    (opts.rest[0] === "preview" ||
      opts.rest[0] === "apply" ||
      opts.rest[0] === "status")
  ) {
    return await cmdAgentSpawn(opts.rest[0], opts);
  }
  if (cmd === "spawn") {
    process.stderr.write(
      "dure spawn is deprecated. Use dure run, which uses the same backend Run.\n",
    );
    return await cmdRun(opts, { legacySpawn: true });
  }
  if (cmd === "workflow") return await cmdWorkflow(opts.rest[0], opts);
  if (cmd === "spaces") return await cmdSpaces(opts.rest[0], opts);
  if (cmd === "workspace") return await cmdWorkspace(opts);
  if (cmd === "__ssh") return await cmdInternalSsh(rest);
  if (cmd === "install") return await cmdInstall(opts);
  if (cmd === "doctor") return await cmdDoctor(opts);
  if (cmd === "hooks") return cmdHooks(opts.rest[0], opts);
  if (cmd === "feedback") {
    // Never needs the app registry — this is the one thing an agent should
    // be able to do even when the app has never run.
    const { FEEDBACK_HELP, runFeedbackCommand, classifyFeedbackArgs, formatFeedbackError } =
      await import("./lib/feedback-command.mjs");
    // Classified against the RAW argv (`rest`), not `opts` — parseOpts has
    // already consumed the evidence of a disallowed or misplaced flag by
    // the time `opts` exists. The only options are feedback's own
    // (--kind/--contact/--json/--yes/--help/-h); any other flag-shaped
    // token is rejected wherever it appears, and an own flag after the
    // first positional word is rejected too, instead of being silently
    // swallowed (or, for --help/-h, silently discarding the report while
    // printing usage instead). A backstop also confirms the scan's own
    // idea of "the text" agrees with parseOpts's actual result. See
    // classifyFeedbackArgs's doc comment.
    const classified = classifyFeedbackArgs(rest);
    if (classified.outcome === "help") {
      // The command's own usage, not the top-level HELP: an agent asking
      // `dure feedback --help` needs the option set, the limits and the
      // `--` rule, none of which the command index carries.
      process.stdout.write(`${FEEDBACK_HELP}\n`);
      return;
    }
    if (classified.outcome === "error") {
      const message =
        classified.token !== undefined
          ? `Unrecognized flag "${classified.token}" for dure feedback: options must come before the text and must be one of --kind, --contact, --json, --yes, --help. If this is meant to be feedback text, put your text after a literal "--", or pipe it via stdin.`
          : "dure feedback's argument scan and the shared parser disagree about the feedback text — refusing to send a possibly corrupted report. This is an internal inconsistency; please report it.";
      process.stderr.write(formatFeedbackError(message, opts.json));
      process.exitCode = 2;
      return;
    }
    process.exitCode = await runFeedbackCommand(opts);
    return;
  }
  if ((cmd === "checkpoint" || cmd === "comment") && opts.hookJson) {
    // Checkpoint feature retired 2026-08-27 — the line was never read, and
    // agent self-narration duplicates the attention authority. Registered
    // SessionStart hooks keep calling this until uninstalled; a valid no-op
    // JSON keeps every provider quiet (Gemini requires parseable stdout).
    process.stdout.write("{}\n");
    return;
  }
  if (cmd === "read") {
    await cmdRead(opts.rest[0], opts);
    return;
  }
  if (cmd === "transcript") {
    await cmdTranscript(opts.rest[0], opts);
    return;
  }
  if (cmd === "attach") return await cmdAttach(opts);
  if (cmd === "tui") return await cmdTui(opts);
  const reg = loadRegistry();
  switch (cmd) {
    case "logs":
      await cmdLogs(reg, resolve(reg, opts.rest[0]), opts.lines || 2000);
      break;
    case "enter": {
      // 이미 입력창에 떠 있는 프롬프트를 제출한다(빈 텍스트 + Enter).
      // 관리형 에이전트에서 spawn/전달이 Enter를 빠뜨렸을 때의 구제책.
      const agent = resolve(reg, opts.rest[0]);
      await sendText(
        reg,
        agent,
        "",
        true,
        opts.windowLabel,
        opts.idempotencyKey,
      ).catch((error) => {
        if (error?.code !== "dure_send_session_exited") throw error;
        fail(error.message);
      });
      process.stdout.write(`\x1b[32m✓\x1b[0m Sent Enter to ${agent.name}\n`);
      break;
    }
    case "whoami":
    case "name":
      cmdWhoami(reg, opts);
      break;
    case "skills":
      cmdSkills(reg, opts.rest[0], opts);
      break;
    default:
      fail(`Unknown command: ${cmd}\n\n${HELP}`);
  }
}

await runEntryPoint(async () => {
  prepareInvocation();
  await main();
});
