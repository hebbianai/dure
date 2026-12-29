import { parseBatch } from "./inbox-wake-policy.mjs";
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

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


/** Why this backend can't record a Run's notify policy, or null. */
export const childResultPolicyUnsupported = (backend) =>
  backendCapabilityUnsupported(backend, CHILD_RESULT_POLICY_CAPABILITY, "set which outcomes reach a parent");

function validPolicy(value, operationId) {
  return value?.schemaVersion === 1 && value.operationId === operationId &&
    isDureDomainIdV1(value.agentId) && CHILD_RESULT_NOTIFY_MODES.includes(value.notify) &&
    (value.updatedAtMs === null || (Number.isSafeInteger(value.updatedAtMs) && value.updatedAtMs >= 0));
}

/** The policy a new Run records with its `parent`, or undefined for nothing
 * to record: a Run nobody hears of already tells nobody. */
export function runNotifyPolicy(notify, parent) {
  if (parent !== undefined || notify === undefined) return notify;
  if (notify === "none") return undefined;
  throw Object.assign(new Error(`--notify ${notify} needs a parent, and this Run records none (--no-parent, or no ` +
    "calling agent the backend can record). Name one with --parent, or drop --notify."), { code: "run_notify_parent_missing" });
}

export function runNotifications({ notify, notifyBatch }, parent) {
  return { notify: runNotifyPolicy(notify, parent),
    notifyBatchMs: notifyBatch === undefined ? undefined : parseBatch(notifyBatch, "--notify-batch") };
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
  const refused = backendCapabilityUnsupported(backend, FINAL_RESPONSE_CAPABILITY, "read an Agent's last response");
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
  return `${name}: notify ${policy.notify}`;
}

export function formatFinalResponse(answer, { name, selector } = {}) {
  if (answer.response === null) {
    return `${name} has no finished turn to show yet. ` + (answer.interface === "chat"
      ? `Read its conversation with ${dureCommandLine(["transcript", selector])}.`
      : `Read its terminal with ${dureCommandLine(["read", selector])}.`);
  }
  return answer.truncated ? `${answer.response}\n\n(The response is longer; this is its first 192 KiB.)`
    : answer.response;
}
