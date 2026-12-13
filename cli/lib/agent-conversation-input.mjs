/**
 * `dure send` straight into an Agent's chat conversation on its backend, for
 * a chat Agent that no running app takes input for, such as a Run that
 * `dure run --runtime chat` started on a computer without the app (#1797).
 *
 * It follows the rule the desktop composer, the phone and Slack follow: a new
 * turn while the conversation is idle, steered into the running turn
 * otherwise, and queued for the next turn when the provider cannot steer or
 * is not running (input waiting in the queue makes the backend start the
 * provider again). Each send is one attempt with its own IDs; an answer that
 * is lost is never retried.
 */
import { randomUUID } from "node:crypto";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatRunCandidates, listRunRecords, selectRunRecord } from "./run-agent-selection.mjs";
import { requireSendBackend, sendBackendUnconfigured } from "./send-backend-refusal.mjs";

const INSPECT = "agent_conversation.inspect";
const READ = "agent_conversation.read";
const READ_CAPABILITY = "agent_conversation.read.v7";
const START = "agent_conversation.start_turn";
const STEER = "agent_conversation.steer_turn";
const ENQUEUE = "agent_conversation.enqueue_turn";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

/** The backend's own refusals of a write: it did nothing, so the same send
 * may be made again. Any other failure may have delivered. */
const REFUSALS = new Set([
  "agent_conversation_not_found", "agent_conversation_request_invalid",
  "agent_conversation_runtime_unavailable", "agent_conversation_provider_failed",
  "agent_conversation_steer_unsupported", "recovering", "backend_busy",
]);

/** Refusals after which the message waits in the conversation's queue. */
const QUEUE_INSTEAD = new Set(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable"]);

function remoteCode(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_remote_error"
    ? error.details?.code : undefined;
}

/** The backend predates the operation, or does not serve it to this CLI. */
function unsupported(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_capability_missing";
}

function failureCode(error) {
  return remoteCode(error) ?? error?.code ?? "request_failed";
}

async function ask({ backend, requestBackend }, operation, capability, body) {
  const response = await requestBackend(backend.profile, { operation, requiredCapabilities: [capability], body },
    { ...backend.transportOptions, maxResponseBytes: MAX_RESPONSE_BYTES });
  return response.result;
}

/** The Agent's conversation on this backend, or null when it has none: a
 * terminal Agent, or one this backend never ran. */
async function conversationOf(route, agentId) {
  let result;
  try {
    result = await ask(route, INSPECT, INSPECT, { schemaVersion: 1, agentId });
  } catch (error) {
    if (unsupported(error) || remoteCode(error) === "agent_conversation_not_found") return null;
    throw error;
  }
  const binding = result?.binding;
  if (binding === null) return null;
  if (binding?.agentId !== agentId || !isDureDomainIdV1(binding.interactionSessionId)) {
    throw Object.assign(new Error("invalid conversation binding"), { code: "agent_conversation_response_invalid" });
  }
  return binding;
}

/** The one Run record the selector names, undefined when none does. A name
 * several Runs share refuses with the command that selects each one. */
async function selectedRun(route, selector) {
  let listed;
  try {
    listed = await listRunRecords({ ...route, selector });
  } catch (error) {
    if (unsupported(error)) return undefined;
    throw error;
  }
  if (listed.error) throw Object.assign(new Error(listed.error.code), { code: listed.error.code });
  const selection = await selectRunRecord({ ...route, page: listed.page, selector, retry: (agentId) => ["send", agentId] });
  if (selection.error) {
    throw Object.assign(new Error([selection.error.message, ...formatRunCandidates(selection.error.candidates),
      "Nothing was sent."].join("\n")), { code: selection.error.code, refusal: true });
  }
  return selection.run;
}

/** The chat Agent a selector names on this backend, for a selector the
 * app's Agent list does not hold: a Run name, Run ID or Agent ID whose Agent
 * has a conversation. Null leaves the selector an exact Session ID. A
 * backend that cannot answer refuses the send, as reading the target's send
 * delivery there would. */
export async function findChatAgent({ selector, backend, requestBackend = performBackendProfileRequest }) {
  if (sendBackendUnconfigured(backend) || !isDureDomainIdV1(selector)) return null;
  requireSendBackend(backend);
  const route = { backend, requestBackend };
  try {
    const run = await selectedRun(route, selector);
    const agentId = run?.agentId ?? selector;
    const binding = await conversationOf(route, agentId);
    if (!binding) return null;
    return {
      id: agentId, name: run?.name ?? agentId,
      interactionProfile: { schemaVersion: 1, kind: "structured_protocol",
        backendProfileId: backend.profile.id, interactionSessionId: binding.interactionSessionId },
    };
  } catch (error) {
    if (error.refusal) throw error;
    throw new Error(`Could not look up ${selector} on backend ${backend.profile.id} (${failureCode(error)}). Nothing was sent.`,
      { cause: error });
  }
}

/** The Agent's current conversation as its newest page shows it, with the
 * turn that runs now, if any. Nothing is written yet. */
async function currentPage(route, agent) {
  try {
    const binding = await conversationOf(route, agent.id);
    if (!binding) throw Object.assign(new Error("no conversation"), { code: "agent_conversation_not_found" });
    const { read } = await ask(route, READ, READ_CAPABILITY, { schemaVersion: 1,
      interactionSessionId: binding.interactionSessionId, direction: "tail", cursor: null, limit: 1 });
    if (read?.type !== "page" || read.page?.binding?.interactionSessionId !== binding.interactionSessionId) {
      throw Object.assign(new Error("conversation changed"), { code: "agent_conversation_changed" });
    }
    return read.page;
  } catch (error) {
    throw new Error(`Could not read ${agentDisplayName(agent)}'s conversation on backend ` +
      `${route.backend.profile.id} (${failureCode(error)}). Nothing was sent.`, { cause: error });
  }
}

/** One write of the message, once. Returns the refusal that sends it to the
 * queue instead; throws when the receipt is not one of `accepted`. */
async function writeTurn(route, agent, operation, intent, accepted) {
  const name = agentDisplayName(agent);
  const transcript = `dure transcript ${agent.id}`;
  let receipt;
  try {
    ({ receipt } = await ask(route, operation, operation, intent));
  } catch (error) {
    const code = failureCode(error);
    if (QUEUE_INSTEAD.has(code) && operation !== ENQUEUE) return code;
    throw new Error(REFUSALS.has(code) || unsupported(error)
      ? `${name}'s conversation refused the message (${code}). Nothing was sent.`
      : `Delivery to ${name}'s conversation is uncertain (${code}) and was not retried. ` +
        `Read it with ${transcript} before sending again.`, { cause: error });
  }
  if (accepted.includes(receipt?.state)) return null;
  if (receipt?.state === "failed") {
    const detail = [receipt.providerReceipt?.errorCode, receipt.providerReceipt?.errorDetail].filter(Boolean).join(": ");
    throw new Error(`${name}'s provider did not take the message${detail ? ` (${detail})` : ""}. ` +
      `Read the conversation with ${transcript}.`);
  }
  throw new Error(`Delivery to ${name}'s conversation is unconfirmed (${receipt?.state ?? "no receipt"}) and was ` +
    `not retried. Read it with ${transcript} before sending again.`);
}

/** Sends `text` as the chat Agent's next message and returns the input
 * receipt `dure send` prints: delivery `sent`, `steered` or `queued`. */
export async function sendAgentConversationInput({
  agent, text, backend, requestBackend = performBackendProfileRequest, now = Date.now, newId = randomUUID,
}) {
  requireSendBackend(backend);
  const route = { backend, requestBackend };
  const page = await currentPage(route, agent);
  const intent = (turnId) => ({ schemaVersion: 1, interactionSessionId: page.binding.interactionSessionId,
    runtime: page.binding.runtime, turnId, clientMessageId: `cli-message-${newId()}`, input: text,
    requestedAtMs: now() });
  const received = (delivery) => ({
    agentId: agent.id, sessionId: page.binding.interactionSessionId, enter: true,
    byteLength: Buffer.byteLength(text, "utf8") + 1, receipt: { kind: "structured_chat", delivery },
  });
  const active = page.activeTurn;
  const turn = active
    ? { operation: STEER, intent: intent(active.turnId), delivery: "steered" }
    : { operation: START, intent: intent(`cli-turn-${newId()}`), delivery: "sent" };
  const queueInstead = await writeTurn(route, agent, turn.operation, turn.intent, ["accepted"]);
  if (!queueInstead) return received(turn.delivery);
  await writeTurn(route, agent, ENQUEUE, intent(`cli-turn-${newId()}`), ["queued", "dispatched"]);
  if (queueInstead === "agent_conversation_runtime_unavailable") {
    process.stderr.write(`${agentDisplayName(agent)}'s provider is not running, so the message waits in its queue ` +
      "and starts a turn when the provider runs again. Dure starts it again by itself unless the Agent was stopped.\n");
  }
  return received("queued");
}
