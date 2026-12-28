import { createHash } from "node:crypto";
import { runBoundedCommand } from "./bounded-command.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";

const NATIVE_QUERY_TIMEOUT_MS = 5_000;
const HOST_ABSENT_CAPABILITY = "managed_rehost_host_absent_start_v1";
const REPLACEMENT_START_CAPABILITY = "managed_rehost_replacement_start_v1";

/** A successful native query's JSON object; undefined for any other answer. */
function parsedObject(response) {
  if (response?.kind !== "success") return undefined;
  try {
    const parsed = JSON.parse(response.stdout);
    return parsed && typeof parsed === "object" ? parsed : undefined;
  } catch {
    return undefined;
  }
}

async function supportsRehostCapability(capability, { command, run = runBoundedCommand }) {
  const response = await run([command, "capabilities", "--json"], { timeoutMs: NATIVE_QUERY_TIMEOUT_MS });
  return supportsHmuxCapability(parsedObject(response), capability);
}

/** Whether the local runtime can prove a Host is gone before it replaces the source. */
export const supportsHostAbsentStart = (options) => supportsRehostCapability(HOST_ABSENT_CAPABILITY, options);

/** Whether a rehost start can carry an explicit replacement launch for the same conversation. */
export const supportsReplacementStart = (options) => supportsRehostCapability(REPLACEMENT_START_CAPABILITY, options);

/**
 * Hmux's current observation of one exact session: null when Hmux reports it
 * has no record of that session, undefined when it gave no answer.
 */
export async function readSourceSession({ command, run = runBoundedCommand, sessionId, workspaceId }) {
  const response = await run([command, "--json", "session", "show", sessionId, "--workspace", workspaceId],
    { timeoutMs: NATIVE_QUERY_TIMEOUT_MS, maxCaptureBytes: 1024 * 1024 });
  // hmux-client's SessionNotFound, which session show prints as text even with --json.
  if (response?.kind === "nonzero" && typeof response.stderr === "string" &&
      response.stderr.includes(`Hmux session ${JSON.stringify(sessionId)} was not found`)) return null;
  return parsedObject(response);
}

/**
 * Classify Hmux's observation of the exact selected session. `target.source`
 * is the backend's selected generation; `target.conversationId` the provider
 * conversation it recorded. Only a Host that stopped answering can restore
 * behind the Host-absence fence, which the native broker proves again.
 */
export function classifySourceSession(session, target, { includeExited }) {
  if (session.host_instance_id !== target.source.hostInstanceId ||
      session.terminal_epoch !== target.source.terminalEpoch) {
    return session.health === "healthy" ? { outcome: "running" } : { outcome: "skipped", reason: "runtime_generation_changed" };
  }
  const conversationId = target.conversationId ?? session.providerConversationIdentity?.conversation_id ?? null;
  const restore = (extra) => conversationId
    ? { outcome: "restore", conversationId, ...extra }
    : { outcome: "skipped", reason: "no_conversation_id" };
  switch (session.health) {
    case "healthy": return { outcome: "running" };
    case "stale_transport": return restore({ requireHostAbsent: true });
    // An exited tombstone is the Host's own proof, and its generation cannot
    // satisfy the live-Host socket check.
    case "exited": return includeExited ? restore({ requireHostAbsent: false }) : { outcome: "skipped", reason: "provider_exited" };
    case "incompatible_protocol": return { outcome: "skipped", reason: "host_incompatible" };
    default: return { outcome: "skipped", reason: "host_state_unknown" };
  }
}

/**
 * Whether Hmux shows the exact Terminal session a committed runtime switch
 * selected as already exited. The backend commits a target whose provider
 * exited as it started, so recovery can resume it; true means nothing runs.
 * False for a running or later generation, or when Hmux gave no answer.
 */
export async function nativeTargetExited({ receipt, command, run = runBoundedCommand }) {
  const target = receipt?.authority?.interactionProfile === "native_cli" ? receipt.authority.authority : undefined;
  const sessionId = target?.binding?.sessionId;
  const workspaceId = target?.runtimeWorkspaceId;
  if (!command || ![sessionId, workspaceId].every((id) => typeof id === "string" && id.length > 0)) return false;
  const session = await readSourceSession({ command, run, sessionId, workspaceId });
  return session?.health === "exited" && session.host_instance_id === target.hostInstanceId &&
    session.terminal_epoch === target.terminalEpoch;
}

/** The conversation a running terminal session on this computer names. */
export async function runningConversation({ source, backend, native }) {
  const terminal = source?.authority?.interactionProfile === "native_cli" ? source.authority.authority : undefined;
  if (!terminal || !native.command || backend.profile.transport?.kind !== "local") return undefined;
  const session = await readSourceSession({ ...native, sessionId: terminal.binding.sessionId, workspaceId: terminal.runtimeWorkspaceId });
  return session?.health === "healthy" && session.host_instance_id === terminal.hostInstanceId &&
    session.terminal_epoch === terminal.terminalEpoch ? session.providerConversationIdentity?.conversation_id : undefined;
}

/** One operation per gone source generation, so every restore of it continues the same one. */
export function hostAbsentOperationId({ source, workspaceId, sessionId }) {
  const digest = createHash("sha256")
    .update(["dure-resume-all-v1", workspaceId, sessionId, source.hostInstanceId, source.terminalEpoch].join("\0"))
    .digest("hex");
  return `resume-all-${digest.slice(0, 48)}`;
}
