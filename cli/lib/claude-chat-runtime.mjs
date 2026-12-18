import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import {
  resolveBundledClaudeStructuredRuntime,
  resolveBundledClaudeStructuredRuntimePayload,
} from "./claude-structured-runtime.mjs";
import { appHome } from "./backend-profiles.mjs";

// Claude chat Runs need the pinned `claude` executable under
// <DURE_HOME>/runtimes/claude-code. The backend's Claude host downloads it on
// the first turn. A host can also download it ahead of time with the payload's
// own driver code, so a failure shows when the host is set up instead of as
// that first turn's failure.

const RUNTIME_ROOT = ["runtimes", "claude-code"];
const NOT_PROVISIONED = new Set(["artifact_unavailable", "root_unavailable"]);

function driverModule(payload, name) {
  return import(pathToFileURL(join(dirname(payload.hostEntrypoint), name)).href);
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
    return { state: "unavailable", reason: reasonOf(error) };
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
    return {
      state: NOT_PROVISIONED.has(reason) ? "not_provisioned" : "unavailable",
      reason,
      ...versions,
      runtimeRoot,
    };
  }
}

/** Download and install the pinned runtime now, then report its state. A failed
 * download keeps its reason; the first chat turn tries again. */
export async function prepareClaudeChatRuntime({ cliScriptPath, environment = process.env }) {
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

const GUIDANCE = Object.freeze({
  current: () => "Claude chat Runs can start on this host.",
  not_provisioned: ({ reason }) =>
    `Claude chat Runs download it on their first turn${
      NOT_PROVISIONED.has(reason) ? "" : `, and downloading it here failed (${reason})`
    }. Run dure backend prepare on this host to download it now.`,
  unavailable: ({ reason }) => `Claude chat Runs cannot start on this host (${reason}).`,
});

/** `dure doctor`'s entry for the runtime, in its dependency shape. */
export function claudeChatRuntimeDependency(runtime) {
  return {
    id: "claude-chat-runtime",
    label: "Claude chat runtime",
    ok: runtime.state === "current",
    state: runtime.state,
    ...(runtime.state === "not_provisioned" ? { fixCommand: "dure backend prepare" } : {}),
    guidance: GUIDANCE[runtime.state](runtime),
    details: runtime,
  };
}
