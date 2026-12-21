import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import {
  BUNDLE_FAULT_REPAIRS,
  resolveBundledClaudeStructuredRuntime,
  resolveBundledClaudeStructuredRuntimePayload,
} from "./claude-structured-runtime.mjs";
import { appHome } from "./backend-profiles.mjs";

// Claude chat Runs need the pinned `claude` executable under
// <DURE_HOME>/runtimes/claude-code, about 290 MiB. The backend's Claude host
// downloads it when the first Claude chat starts, so a host that never runs one
// never holds it. A host can also download it ahead of time with the payload's
// own driver code: an update does where an earlier one is, so the first Claude
// chat after it doesn't wait for the download.

const RUNTIME_ROOT = ["runtimes", "claude-code"];
const NOT_PROVISIONED = new Set(["artifact_unavailable", "root_unavailable"]);

function driverModule(payload, name) {
  return import(pathToFileURL(join(dirname(payload.hostEntrypoint), name)).href);
}

/** Whether this host has any version of the runtime, such as an earlier one. */
async function hasRuntime({ cliScriptPath, environment }) {
  try {
    const payload = resolveBundledClaudeStructuredRuntimePayload({ cliScriptPath });
    if (payload === null) return false;
    const { hasClaudeRuntimeArtifact } = await driverModule(payload, "claude-runtime-artifact.mjs");
    return hasClaudeRuntimeArtifact(join(appHome(environment), ...RUNTIME_ROOT));
  } catch {
    // Inspecting the host names what is wrong.
    return false;
  }
}

/** What the runtime needs on this host and what is free there, in bytes. */
async function runtimeRoom(payload, runtimeRoot) {
  const [{ pinnedClaudeRuntimeSource }, { claudeRuntimeRoom, lacksRoom }] = await Promise.all([
    driverModule(payload, "sdk-runtime.mjs"),
    driverModule(payload, "claude-runtime-provision.mjs"),
  ]);
  const { executableSize } = pinnedClaudeRuntimeSource();
  const room = claudeRuntimeRoom({ executableSize, runtimeRoot });
  return { ...room, enough: !lacksRoom(room) };
}

function reasonOf(error) {
  return typeof error?.reason === "string" ? error.reason : (error?.code ?? "unreadable");
}

/** The pinned runtime's state on this host. Reads only; downloads nothing. */
export async function inspectClaudeChatRuntime({ cliScriptPath, environment = process.env }) {
  let payload;
  try {
    payload = resolveBundledClaudeStructuredRuntimePayload({ cliScriptPath });
  } catch (error) {
    return { state: "unavailable", reason: reasonOf(error), ...(error?.fault ? { fault: error.fault } : {}) };
  }
  if (payload === null) return { state: "unavailable", reason: "payload_absent" };
  const versions = {
    sdkVersion: payload.sdkVersion,
    claudeCodeVersion: payload.claudeCodeVersion,
  };
  const runtimeRoot = join(appHome(environment), ...RUNTIME_ROOT);
  try {
    const { claudeRuntimeTarget, resolveClaudeRuntimeArtifact } = await driverModule(
      payload,
      "claude-runtime-artifact.mjs",
    );
    const target = claudeRuntimeTarget();
    await resolveClaudeRuntimeArtifact({ ...versions, runtimeRoot, target });
    return { state: "current", reason: null, ...versions, target, runtimeRoot };
  } catch (error) {
    const reason = reasonOf(error);
    if (!NOT_PROVISIONED.has(reason)) {
      return { state: "unavailable", reason, ...versions, runtimeRoot };
    }
    let room;
    try {
      room = await runtimeRoom(payload, runtimeRoot);
    } catch (unreadable) {
      return { state: "unavailable", reason: reasonOf(unreadable), ...versions, runtimeRoot };
    }
    return { state: "not_provisioned", reason, room, ...versions, runtimeRoot };
  }
}

/** Download and install the pinned runtime now, then report its state; with
 * `onlyIfPresent`, only where any version of it is there. A failed download keeps its
 * reason; the next Claude chat tries again. */
export async function prepareClaudeChatRuntime({
  cliScriptPath,
  environment = process.env,
  onlyIfPresent = false,
}) {
  if (onlyIfPresent && !(await hasRuntime({ cliScriptPath, environment }))) {
    return inspectClaudeChatRuntime({ cliScriptPath, environment });
  }
  let attempt = null;
  try {
    const runtime = resolveBundledClaudeStructuredRuntime({
      appRoot: appHome(environment),
      cliScriptPath,
    });
    if (runtime !== null) {
      const [{ loadPinnedClaudeSdkRuntime }, { ensureClaudeRuntimeArtifact }] = await Promise.all([
        driverModule(runtime, "sdk-runtime.mjs"),
        driverModule(runtime, "claude-runtime-provision.mjs"),
      ]);
      const sdk = await loadPinnedClaudeSdkRuntime();
      await ensureClaudeRuntimeArtifact({
        claudeCodeVersion: sdk.metadata.claudeCodeVersion,
        runtimeRoot: runtime.runtimeRoot,
        runtimeSource: sdk.runtimeSource,
        sdkVersion: sdk.metadata.sdkVersion,
      });
    }
  } catch (error) {
    attempt = reasonOf(error);
  }
  const inspected = await inspectClaudeChatRuntime({ cliScriptPath, environment });
  return attempt === null || inspected.state === "current"
    ? inspected
    : { ...inspected, reason: attempt };
}

const megabytes = (bytes) => `${Math.ceil(bytes / (1024 * 1024))} MB`;

/** Whether the next Claude chat can download the runtime, as far as known. */
const downloadsItself = ({ reason, room }) => NOT_PROVISIONED.has(reason) && room.enough;

function notProvisionedGuidance({ reason, room }) {
  if (!room.enough) {
    return (
      `Claude chats need it. It takes ${megabytes(room.neededBytes)} in this host's home, where ` +
      `${megabytes(room.freeBytes)} is free. Once there is room, the next Claude chat downloads it.`
    );
  }
  if (NOT_PROVISIONED.has(reason)) {
    return (
      "Not here yet: the first Claude chat on this host downloads it, " +
      `which takes ${megabytes(room.neededBytes)} in its home.`
    );
  }
  return (
    `Downloading it here failed (${reason}). The next Claude chat tries again; ` +
    "run dure backend prepare on this host to download it now."
  );
}

const GUIDANCE = Object.freeze({
  current: () => "Claude chats can start on this host.",
  not_provisioned: notProvisionedGuidance,
  unavailable: ({ reason, fault }) => {
    const repair = BUNDLE_FAULT_REPAIRS[fault];
    return repair
      ? `Claude chats cannot start on this host: ${repair.problem} (${reason}). ` +
          `Run ${repair.command} to ${repair.remedy}.`
      : `Claude chats cannot start on this host (${reason}).`;
  },
});

/** The command that makes the runtime ready, when there is one. */
function fixCommandOf(runtime, ok) {
  const repair = BUNDLE_FAULT_REPAIRS[runtime.fault];
  if (repair) return repair.command;
  return runtime.state === "not_provisioned" && !ok && runtime.room.enough
    ? "dure backend prepare"
    : undefined;
}

/** `dure doctor`'s entry for the runtime, in its dependency shape. A runtime
 * that the first Claude chat can still download is nothing to fix. */
export function claudeChatRuntimeDependency(runtime) {
  const ok =
    runtime.state === "current" || (runtime.state === "not_provisioned" && downloadsItself(runtime));
  const fixCommand = fixCommandOf(runtime, ok);
  return {
    id: "claude-chat-runtime",
    label: "Claude chat runtime",
    ok,
    state: runtime.state,
    ...(fixCommand ? { fixCommand } : {}),
    guidance: GUIDANCE[runtime.state](runtime),
    details: runtime,
  };
}
