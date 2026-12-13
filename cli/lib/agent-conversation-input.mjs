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
import { agentRuntimeChatBinding } from "./contracts/agent-runtime.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatRunCandidates, inspectAgentRuntime, listRunRecords } from "./run-agent-selection.mjs";
import { requireSendBackend, sendBackendUnconfigured } from "./send-backend-refusal.mjs";

const READ = "agent_conversation.read";
const READ_CAPABILITY = "agent_conversation.read.v7";
const START = "agent_conversation.start_turn";
const STEER = "agent_conversation.steer_turn";
const ENQUEUE = "agent_conversation.enqueue_turn";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
const CAPABILITY_MISSING = "backend_transport_capability_missing";

/** The backend's own refusals of a write: it did nothing, so the same send
 * may be made again. Any other failure may have delivered. */
const REFUSALS = new Set([
  "agent_conversation_not_found", "agent_conversation_request_invalid",
  "agent_conversation_runtime_unavailable", "agent_conversation_provider_failed",
  "agent_conversation_steer_unsupported", "recovering", "backend_busy", CAPABILITY_MISSING,
]);

/** Refusals after which the message waits in the conversation's queue. */
const QUEUE_INSTEAD = new Set(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable"]);

function failureCode(error) {
  const remote = error instanceof BackendTransportError && error.code === "backend_transport_remote_error"
    ? error.details?.code : undefined;
  return remote ?? error?.code ?? "request_failed";
}

function failed(code) {
  return Object.assign(new Error(code), { code });
}

async function ask({ backend, requestBackend }, operation, capability, body) {
  const response = await requestBackend(backend.profile, { operation, requiredCapabilities: [capability], body },
    { ...backend.transportOptions, maxResponseBytes: MAX_RESPONSE_BYTES });
  return response.result;
}

/** The conversation an Agent runs on now, or undefined when it does not run
 * as chat now: it runs in its terminal (which keeps its earlier
 * conversation), is stopped or changing runtime, or this backend does not
 * manage it. The backend's runtime view decides, as for its own inbox. */
async function currentChat(route, agentId) {
  const { observation, error } = await inspectAgentRuntime(route, agentId);
  if (error?.code === CAPABILITY_MISSING) return undefined;
  if (error) throw failed(error.code);
  return agentRuntimeChatBinding(observation);
}

/** The Runs a selector names by name, Run ID or Agent ID; an Agent ID with
 * no Run (an Agent the app launched) names itself. */
async function namedRuns(route, selector) {
  let listed;
  try {
    listed = await listRunRecords({ ...route, selector });
  } catch (error) {
    if (error?.code !== CAPABILITY_MISSING) throw error;
  }
  if (listed?.error) throw failed(listed.error.code);
  const runs = listed?.page.runs ?? [];
  if (listed?.page.nextCursor) {
    throw Object.assign(new Error(`More than ${runs.length} Runs match ${selector}. Send to one by its Agent ID. ` +
      "Nothing was sent."), { refusal: true });
  }
  const exact = runs.filter((run) => run.agentId === selector);
  return exact.length ? exact : runs.length ? runs : [{ agentId: selector, name: selector }];
}

/** The chat Agent a selector names on this backend, for a selector the
 * app's Agent list does not hold: a Run name, Run ID or Agent ID whose Agent
 * runs as chat now. Null leaves the selector an exact Session ID. Several
 * such Agents refuse with the send for each; a backend that cannot answer
 * refuses the send, as reading the target's send delivery there would. */
export async function findChatAgent({ selector, backend, requestBackend = performBackendProfileRequest }) {
  if (sendBackendUnconfigured(backend) || !isDureDomainIdV1(selector)) return null;
  requireSendBackend(backend);
  const route = { backend, requestBackend };
  const chats = [];
  try {
    for (const run of await namedRuns(route, selector)) {
      const binding = await currentChat(route, run.agentId);
      if (binding) chats.push({ run, binding });
    }
  } catch (error) {
    if (error.refusal) throw error;
    throw new Error(`Could not look up ${selector} on backend ${backend.profile.id} (${failureCode(error)}). Nothing was sent.`,
      { cause: error });
  }
  if (chats.length > 1) {
    throw new Error([`${chats.length} chat Agents match ${selector}. Retry with one of them:`,
      ...formatRunCandidates(chats.map(({ run }) => ({ ...run, retry: ["send", run.agentId] }))),
      "Nothing was sent."].join("\n"));
  }
  const [chat] = chats;
  return chat ? {
    id: chat.run.agentId, name: chat.run.name,
    interactionProfile: { schemaVersion: 1, kind: "structured_protocol",
      backendProfileId: backend.profile.id, interactionSessionId: chat.binding.interactionSessionId },
  } : null;
}

/** The Agent's current conversation as its newest page shows it, with the
 * turn that runs now, if any. Nothing is written yet. */
async function currentPage(route, agent) {
  const name = agentDisplayName(agent);
  let binding;
  let page;
  try {
    binding = await currentChat(route, agent.id);
    if (binding) {
      const { read } = await ask(route, READ, READ_CAPABILITY, { schemaVersion: 1,
        interactionSessionId: binding.interactionSessionId, direction: "tail", cursor: null, limit: 1 });
      if (read?.type !== "page" || read.page?.binding?.interactionSessionId !== binding.interactionSessionId) {
        throw failed("agent_conversation_changed");
      }
      page = read.page;
    }
  } catch (error) {
    throw new Error(`Could not read ${name}'s conversation on backend ${route.backend.profile.id} ` +
      `(${failureCode(error)}). Nothing was sent.`, { cause: error });
  }
  if (!binding) {
    throw new Error(`${name} does not run as a chat Agent now: it is stopped, changing runtime or moved to its ` +
      "terminal. Nothing was sent.");
  }
  return page;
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
    throw new Error(REFUSALS.has(code)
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
  // The app refuses the same, and the backend would start an empty turn.
  if (!text.trim()) throw new Error("Chat input must not be empty. Nothing was sent.");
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
    process.stderr.write(`${agentDisplayName(agent)}'s provider is not running, so the message waits in its queue; ` +
      "the backend starts the provider again to take it.\n");
  }
  return received("queued");
}
