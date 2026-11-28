import { randomUUID } from "node:crypto";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

/**
 * What a child Run tells the agent that started it. The backend owns both
 * facts: which outcomes reach the parent (the Run's notify policy), and the
 * child's newest answer, which the parent's condensed Message points to.
 */
export const CHILD_RESULT_POLICY_CAPABILITY = "agent_spawn.child_result_delivery.policy.v1";
export const FINAL_RESPONSE_CAPABILITY = "agent_runtime.final_response.read.v1";
export const CHILD_RESULT_NOTIFY_MODES = Object.freeze(["all", "attention", "none"]);

const POLICY_GET = "agent_spawn.child_result_policy.get";
const POLICY_PUT = "agent_spawn.child_result_policy.put";
const FINAL_RESPONSE_READ = "agent_runtime.final_response.read";
const INTERFACES = new Set(["terminal", "chat"]);
/** The backend returns at most 192 KiB of text, which JSON may escape. */
const MAX_FINAL_RESPONSE_BYTES = 2 * 1024 * 1024;

function invalidResponse(message) {
  return Object.assign(new Error(message), { code: "runs_response_invalid" });
}

function unsupported(backend, capability, what) {
  if (backend?.profile?.expected?.capabilities?.includes(capability) === true) return null;
  return {
    code: "backend_capability_unsupported",
    message: `The selected backend can't ${what}. Update Dure on that host.`,
    details: { capability },
  };
}

/** Why this backend can't record a Run's notify policy, or null. */
export const childResultPolicyUnsupported = (backend) =>
  unsupported(backend, CHILD_RESULT_POLICY_CAPABILITY, "set which outcomes reach a parent");

function validPolicy(value, operationId) {
  return value?.schemaVersion === 1 && value.operationId === operationId &&
    isDureDomainIdV1(value.agentId) && CHILD_RESULT_NOTIFY_MODES.includes(value.notify) &&
    (value.updatedAtMs === null || (Number.isSafeInteger(value.updatedAtMs) && value.updatedAtMs >= 0));
}

/** The Run's notify policy; with `notify`, records it first. */
export async function requestChildResultPolicy({ backend, requestBackend, operationId, notify }) {
  const refused = childResultPolicyUnsupported(backend);
  if (refused) return { error: refused };
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: notify === undefined ? POLICY_GET : POLICY_PUT,
    requiredCapabilities: [CHILD_RESULT_POLICY_CAPABILITY],
    body: { schemaVersion: 1, operationId, ...(notify === undefined ? {} : { notify }) },
  }, backend.transportOptions);
  if (!validPolicy(response.result, operationId) || (notify !== undefined && response.result.notify !== notify)) {
    throw invalidResponse("The backend returned an invalid notify policy.");
  }
  return { policy: response.result };
}

/** The Agent's newest answer on the interface it runs on now. */
export async function readFinalResponse({ backend, requestBackend, agentId }) {
  const refused = unsupported(backend, FINAL_RESPONSE_CAPABILITY, "read an Agent's last response");
  if (refused) return { error: refused };
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: FINAL_RESPONSE_READ,
    requiredCapabilities: [FINAL_RESPONSE_CAPABILITY],
    body: { schemaVersion: 1, agentId },
  }, { ...backend.transportOptions, maxResponseBytes: MAX_FINAL_RESPONSE_BYTES });
  const answer = response.result;
  if (answer?.schemaVersion !== 1 || answer.agentId !== agentId || !INTERFACES.has(answer.interface) ||
      (answer.response !== null && typeof answer.response !== "string") || typeof answer.truncated !== "boolean") {
    throw invalidResponse("The backend returned an invalid Agent response.");
  }
  return { answer };
}

export function formatChildResultPolicy(policy, name) {
  return `${name ?? policy.agentId}: notify ${policy.notify}`;
}

export function formatFinalResponse(answer, name) {
  const who = name ?? answer.agentId;
  if (answer.response === null) {
    return `${who} has no finished turn to show yet. ` +
      (answer.interface === "chat" ? `Read its conversation with dure transcript ${answer.agentId}.`
        : `Read its terminal with dure read ${who}.`);
  }
  return answer.truncated ? `${answer.response}\n\n(The response is longer; this is its first 192 KiB.)`
    : answer.response;
}
