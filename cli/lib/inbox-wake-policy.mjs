import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { parseWaitForRoom } from "./wait-duration.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";

export const WAKE_POLICY = "agent_runtime.inbox_wake_policy.v1";
export const WAKE_URGENCY = "orchestration.interaction.wake_urgency_v1";

export const QUIET_NEEDS_INBOX = "--quiet needs a durable inbox because Dure can only type into this terminal.";

export function parseBatch(value, option = "--batch") {
  if (option === "--batch" && value === "off") return null;
  try {
    const { ms } = parseWaitForRoom(value);
    if (ms >= 30000) return ms;
  } catch { /* Use this option's limits below. */ }
  throw Object.assign(new Error(`${option} takes a duration from 30s to 2h${option === "--batch" ? " or off" : ""}.`),
    { code: "runs_request_invalid" });
}

export function batchDuration(ms) {
  if (!ms) return "off";
  if (ms % 3600000 === 0) return `${ms / 3600000} h`;
  return ms % 60000 === 0 ? `${ms / 60000} min` : `${ms / 1000} s`;
}

export const supportsBatch = (backend) => backend?.profile?.expected?.capabilities?.includes(WAKE_POLICY);

export async function requestWakePolicy({ backend, requestBackend, agentId, batchMs, environment }) {
  const refused = backendCapabilityUnsupported(backend, WAKE_POLICY, "hold inbox messages for a digest");
  if (refused) return { error: refused };
  const write = batchMs !== undefined;
  const caller = write ? callerClaim(environment) : null;
  if (write && ((environment?.HMUX_SESSION_ID || environment?.DURE_AGENT_ID) && !caller ||
      caller && (backend.profile.transport.kind === "ssh" || caller.agentId && caller.agentId !== agentId))) {
    return { error: { code: "not_the_agent", message: "Only the recipient or the person can change its digest setting." } };
  }
  const { result } = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: `agent_runtime.inbox_wake_policy.${write ? "put" : "get"}`,
    requiredCapabilities: [WAKE_POLICY],
    body: { schemaVersion: 1, agentId, ...(write && { batchMs }), ...(caller && { caller }) },
  }, backend.transportOptions);
  if (result?.schemaVersion !== 1 || result.agentId !== agentId ||
      !(result.batchMs === null || Number.isSafeInteger(result.batchMs) && result.batchMs >= 30000 && result.batchMs <= 7200000) ||
      (write && result.batchMs !== batchMs)) {
    throw Object.assign(new Error("The backend returned an invalid inbox wake policy."), { code: "runs_response_invalid" });
  }
  return { wakePolicy: result };
}
