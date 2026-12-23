// Per-Agent lifecycle (`persistent` default vs `ephemeral`, `agent_lifecycle.v1`).
// Persistent Agents stay registered until a person removes them. Ephemeral Agents
// (`dure run --ephemeral`, or `dure runs lifecycle <agent> ephemeral`) opt into
// automatic backend cleanup after all observed pull requests merge and the grace
// period elapses, preserving workspaces, worktrees, and conversation history.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";

export const AGENT_LIFECYCLE_CAPABILITY = "agent_lifecycle.v1";
export const AGENT_LIFECYCLE_MODES = Object.freeze(["ephemeral", "persistent"]);
const DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS = 30 * 60 * 1_000;

const LIFECYCLE_GET = "agent_lifecycle.get";
const LIFECYCLE_PUT = "agent_lifecycle.put";

/** Why this backend can't store or change an Agent's lifecycle, or null. */
export const agentLifecycleUnsupported = (backend) =>
  backendCapabilityUnsupported(backend, AGENT_LIFECYCLE_CAPABILITY,
    "configure an Agent's automatic merge cleanup lifecycle");

function validLifecycle(value, agentId) {
  return value?.schemaVersion === 1 &&
    value.agentId === agentId &&
    AGENT_LIFECYCLE_MODES.includes(value.mode) &&
    (value.autoRemoveAfterMergeMs === null ||
      (Number.isSafeInteger(value.autoRemoveAfterMergeMs) && value.autoRemoveAfterMergeMs >= 0)) &&
    (value.updatedAtMs === null ||
      (Number.isSafeInteger(value.updatedAtMs) && value.updatedAtMs >= 0));
}

/** Reads the Agent's lifecycle; with `mode`, records it first. */
export async function requestAgentLifecycle({
  backend,
  requestBackend,
  agentId,
  mode,
  autoRemoveAfterMergeMs,
}) {
  const refused = agentLifecycleUnsupported(backend);
  if (refused) return { error: refused };
  const body = mode === undefined
    ? { schemaVersion: 1, agentId }
    : {
        schemaVersion: 1,
        agentId,
        mode,
        ...(autoRemoveAfterMergeMs === undefined ? {} : { autoRemoveAfterMergeMs }),
      };
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: mode === undefined ? LIFECYCLE_GET : LIFECYCLE_PUT,
    requiredCapabilities: [AGENT_LIFECYCLE_CAPABILITY],
    body,
  }, backend.transportOptions);
  if (!validLifecycle(response.result, agentId) ||
      (mode !== undefined && response.result.mode !== mode)) {
    throw Object.assign(new Error("The backend returned an invalid Agent lifecycle."), {
      code: "runs_response_invalid",
    });
  }
  return { lifecycle: response.result };
}

function formatGraceDuration(ms) {
  const effective = ms ?? DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS;
  if (effective === 0) return "immediately";
  const minutes = Math.round(effective / 60_000);
  if (minutes >= 60 && effective % 3_600_000 === 0) return `${effective / 3_600_000}h`;
  if (effective % 60_000 === 0) return `${minutes}m`;
  return `${Math.round(effective / 1_000)}s`;
}

export function formatAgentLifecycle(lifecycle, name) {
  if (lifecycle.mode === "ephemeral") {
    const grace = formatGraceDuration(lifecycle.autoRemoveAfterMergeMs);
    return `${name}: lifecycle ephemeral (auto-removes ${grace} after all PRs merge when idle)`;
  }
  return `${name}: lifecycle persistent (kept until removed)`;
}

export function formatRunLifecycleLine(run) {
  if (run?.lifecycle?.mode !== "ephemeral") return [];
  const grace = formatGraceDuration(run.lifecycle.autoRemoveAfterMergeMs);
  return [`Lifecycle: ephemeral (auto-removes ${grace} after all PRs merge when idle)`];
}
