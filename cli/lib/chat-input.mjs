import { createHash, randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { ADMISSION_RETRY_PAUSES_MS, BACKEND_ADMISSION_REFUSALS } from "./backend-admission.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { agentInputOutcome, isTurnBoundaryRefusal, settleAgentInput } from "./contracts/agent-input-delivery.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { OUTCOME_UNKNOWN, SendFailure } from "./send-failure.mjs";

// Input to a Chat agent through the backend that owns its conversation,
// whether the app lists the agent or not. The backend decides where it goes:
// into the running turn, a new one, or the conversation's queue
// (`agent_conversation.deliver_input`). For a backend without that operation
// deliverToOlderBackend still decides. It goes in 0.4.0. Only a receipt the
// backend returns counts as delivered; a Chat runtime's terminal never does.

const INSPECT = "agent_conversation.inspect";
export const INSPECT_INPUT = "agent_conversation.inspect_input";
export const READ = "agent_conversation.read";
export const READ_CAPABILITY = "agent_conversation.read.v7";
const START_TURN = "agent_conversation.start_turn";
const STEER_TURN = "agent_conversation.steer_turn";
const ENQUEUE_TURN = "agent_conversation.enqueue_turn";
const DELIVER_INPUT = "agent_conversation.deliver_input";
export const DELIVER_INPUT_CAPABILITY = "agent_conversation.deliver_input.v1";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

/** The backend's own refusals of a write, apart from those the turn-boundary
 * rule settles: it did nothing, so the same send may be repeated. Any other
 * failure of a write may have delivered it. */
const REFUSALS = new Set(["agent_conversation_not_found", "agent_conversation_request_invalid",
  ...BACKEND_ADMISSION_REFUSALS]);

/** The refusals of `deliver_input` that follow a look at what the
 * conversation keeps under the input's ID: other text, or nothing and no way
 * to take it now. They say what became of an earlier attempt as well. */
const LOOKED_UP = new Set(["agent_conversation_conflict", "agent_conversation_runtime_unavailable"]);

/** Where `deliver_input` says input went, as `dure send` reports it. */
const DELIVERED = { started: "sent", steered: "steered", queued: "queued", relaunching: "queued" };

/** A request to the backend that owns a conversation, as every read and
 * write of one makes it: `(operation, body, capability?)` → its result. */
export function conversationRequest({ backend, requestBackend = performBackendProfileRequest, deadlineMs, signal }) {
  return async (operation, body, capability = operation) => (await requestBackend(backend.profile, {
    requestId: randomUUID(), operation, requiredCapabilities: [capability], body,
  }, { ...backend.transportOptions, maxResponseBytes: MAX_RESPONSE_BYTES,
    ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal === undefined ? {} : { signal }) })).result;
}

/** The input's IDs, the same for every send with the same idempotency key, so
 * a repeated send finds the first one instead of sending it again. `queued` is
 * the second ID this client gives it on an older backend, where only a steer
 * recorded as failed consumes the first one without delivering the input. It
 * goes in 0.4.0. */
export function chatInputIds(idempotencyKey) {
  const key = createHash("sha256").update(idempotencyKey).digest("hex").slice(0, 32);
  return {
    direct: { clientMessageId: `dure-send-${key}`, turnId: `dure-send-turn-${key}` },
    queued: { clientMessageId: `dure-send-queued-${key}`, turnId: `dure-send-queued-turn-${key}` },
  };
}

function validBinding(binding, agentId) {
  return record(binding) && binding.schemaVersion === 1 && binding.agentId === agentId &&
    isDureDomainIdV1(binding.interactionSessionId) && record(binding.runtime) &&
    isDureDomainIdV1(binding.runtime.runtimeGeneration) && isDureDomainIdV1(binding.runtime.providerEpoch);
}

/** `agentId`'s conversation binding, or undefined when its backend has none.
 * `call` is a conversationRequest, as in readConversationTail. */
export async function inspectConversation(call, agentId) {
  const binding = (await call(INSPECT, { schemaVersion: 1, agentId }))?.binding;
  return validBinding(binding, agentId) ? binding : undefined;
}

/** The newest page of a conversation, with its running turn and its latest
 * failure, or undefined when the conversation was replaced as it was read. */
export async function readConversationTail(call, interactionSessionId) {
  const read = (await call(READ, {
    schemaVersion: 1, interactionSessionId, direction: "tail", limit: 1,
  }, READ_CAPABILITY))?.read;
  return read?.type === "page" && record(read.page) ? read.page : undefined;
}

/** What the backend's receipt for one input says became of it: the
 * provider's reason when it refused the input, and the client message ID
 * the conversation keeps it under when it took it. */
function delivery(input, ids) {
  const receipt = input?.receipt;
  const outcome = agentInputOutcome({ kind: input?.kind, ...receipt }, ids);
  if (outcome.failed) return { ...outcome, providerReceipt: receipt.providerReceipt };
  return outcome.delivery ? { ...outcome, inputId: ids.clientMessageId } : outcome;
}

export function providerFailure(providerReceipt) {
  const code = typeof providerReceipt?.errorCode === "string" ? providerReceipt.errorCode : null;
  const detail = typeof providerReceipt?.errorDetail === "string" ? providerReceipt.errorDetail : null;
  return [code, detail].filter(Boolean).join(": ") || "no reason given";
}

/** What `deliver_input` answered for the input with `body`'s ID. */
function delivered(answer, body) {
  const receipt = answer?.input?.receipt;
  if (receipt?.intent?.interactionSessionId !== body.interactionSessionId || receipt.intent.input !== body.input) {
    return { uncertain: true };
  }
  if (answer.delivery === "refused") return { failed: true, providerReceipt: receipt.providerReceipt };
  if (answer.delivery === "withdrawn") return { withdrawn: true };
  const delivery = DELIVERED[answer.delivery];
  return delivery ? { delivery, inputId: receipt.intent.clientMessageId } : { uncertain: true };
}

/** Has the backend deliver the input. While the outcome is unknown it asks
 * again under the same ID, which looks the input up and never delivers it
 * twice; `checking` runs once before that. A refusal of the first request
 * sent nothing and is the answer. One of a later request says nothing of the
 * first, unless the backend looked the input up (LOOKED_UP). */
async function deliverInput(call, body, { pause, checking }) {
  for (let attempt = 0; ; attempt += 1) {
    let outcome;
    try {
      outcome = delivered(await call(DELIVER_INPUT, body, DELIVER_INPUT_CAPABILITY), body);
    } catch (error) {
      const refused = backendRefusalCode(error);
      outcome = LOOKED_UP.has(refused) || (attempt === 0 && REFUSALS.has(refused))
        ? { refused, error } : { uncertain: true, error };
    }
    if (!outcome.uncertain || attempt === ADMISSION_RETRY_PAUSES_MS.length) return outcome;
    if (attempt === 0) checking();
    await pause(ADMISSION_RETRY_PAUSES_MS[attempt]);
  }
}

function notSent(code, reason, error) {
  const refusal = backendRefusalCode(error);
  const message = BACKEND_ADMISSION_REFUSALS.has(refusal)
    ? "The backend is busy. Nothing was sent. Run the same command again shortly."
    : `${reason} (${refusal ?? error?.code ?? "request_failed"}). Nothing was sent.`;
  return new SendFailure(code, message, { cause: error });
}

/**
 * Sends `text` as one submitted message to `agentId`'s conversation on
 * `backend`. Returns the input as `dure send` reports it, with a
 * `structured_chat` receipt whose delivery is sent, steered or queued and
 * whose inputId is the client message ID the conversation keeps it under.
 * Throws only SendFailure, when nothing was sent or the outcome is
 * unknown; the message says which, and a send with the same idempotency key
 * is never delivered twice; without one the send is a new message.
 * `beforeWrite({ interactionSessionId, messageIds, cursor, activeTurn })`,
 * when given, runs once before a new message's first write, with the IDs the
 * conversation may keep it under, the cursor its timeline ends at then and
 * the turn running then, if any; what it throws sends nothing.
 * `uncertainNext()` says what to do when the outcome is unknown.
 * `expectedInteractionSessionId`, the conversation the app's Agent list
 * shows, sends nothing when the agent's conversation is another one now.
 */
export async function sendChatInput({
  agentId, text, idempotencyKey: givenKey, backend, requestBackend = performBackendProfileRequest, now = Date.now,
  expectedInteractionSessionId, beforeWrite, uncertainNext, pause = sleep,
  checking = () => process.stderr.write(`Checking whether ${agentId} has the message.\n`),
}) {
  const idempotencyKey = givenKey ?? randomUUID();
  const call = conversationRequest({ backend, requestBackend });
  // Reads come before any write, so a failed one sent nothing.
  const read = async (operation, body, capability) => {
    try {
      return await call(operation, body, capability);
    } catch (error) {
      throw notSent("chat_conversation_unreadable", `Could not read the conversation of ${agentId}`, error);
    }
  };
  const binding = await inspectConversation(read, agentId);
  if (!binding) {
    throw new SendFailure("chat_conversation_unavailable",
      `${agentId} has no chat conversation on this backend. Nothing was sent.`);
  }
  const { interactionSessionId } = binding;
  if (expectedInteractionSessionId !== undefined && interactionSessionId !== expectedInteractionSessionId) {
    throw new SendFailure("chat_conversation_changed",
      `The conversation of ${agentId} on its backend is not the one the app's Agent list shows. Nothing was sent; ` +
      "send again once the app lists its current one.");
  }
  const ids = chatInputIds(idempotencyKey);
  const beforeFirstWrite = async (queuedId, tail) => beforeWrite?.({ interactionSessionId, cursor: tail.finalCursor,
    messageIds: { direct: ids.direct.clientMessageId, queued: queuedId }, activeTurn: tail.activeTurn ?? null });
  const currentTail = async () => {
    const tail = await readConversationTail(read, interactionSessionId);
    if (tail) return tail;
    throw new SendFailure("chat_conversation_unavailable",
      `The conversation of ${agentId} changed while it was read. Nothing was sent; send again.`);
  };
  const keyConflict = () => new SendFailure("idempotency_conflict",
    "This key belongs to a different Chat message. Nothing was sent. Check the original message before retrying.");
  const readFirst = () => uncertainNext?.() ??
    `Read it with dure transcript ${agentId} before sending again with --idempotency-key ${idempotencyKey}.`;
  const input = (outcome) => {
    if (outcome.refused !== undefined) {
      throw notSent("chat_input_refused", `The backend refused the message to ${agentId}`, outcome.error);
    }
    if (outcome.failed) {
      throw new SendFailure("chat_input_failed",
        `${agentId} did not take the message (${providerFailure(outcome.providerReceipt)}).`);
    }
    if (outcome.withdrawn) {
      throw new SendFailure("chat_input_withdrawn",
        `The message to ${agentId} was withdrawn from its queue before a turn took it, and was not sent again. ` +
        "Send it without --idempotency-key to send it as a new message.");
    }
    if (outcome.uncertain) {
      throw new SendFailure("chat_input_uncertain",
        `The backend has not confirmed that ${agentId} took the message; delivery is uncertain and was not retried. ` +
        readFirst(), { deliveryState: OUTCOME_UNKNOWN });
    }
    return {
      agentId, sessionId: interactionSessionId, enter: true, byteLength: Buffer.byteLength(text, "utf8") + 1,
      receipt: { kind: "structured_chat", delivery: outcome.delivery, inputId: outcome.inputId },
    };
  };

  /** What became of the input under `messageIds`, as the conversation keeps
   * it, or null: an earlier send with the same key, or a refused write. */
  const kept = async (messageIds, readInput = read) => {
    const found = (await readInput(INSPECT_INPUT, {
      schemaVersion: 1, interactionSessionId, clientMessageId: messageIds.clientMessageId,
    }))?.input;
    if (!found) return null;
    // The app broker also rejects a key reused for different text. Check
    // the recorded input before treating it as a receipt for this send.
    const intent = found?.receipt?.intent;
    if (intent?.interactionSessionId !== interactionSessionId || typeof intent.input !== "string" ||
        intent.clientMessageId !== messageIds.clientMessageId) return { uncertain: true };
    if (intent.input !== text) throw keyConflict();
    return delivery(found, messageIds);
  };

  if (!backend.profile.expected?.capabilities?.includes(DELIVER_INPUT_CAPABILITY)) {
    return input(await deliverToOlderBackend({ call, kept, currentTail, beforeFirstWrite, ids, text,
      interactionSessionId, now, runtime: binding.runtime, unconfirmed: (error) =>
      new SendFailure("chat_input_uncertain",
        `Dure could not confirm the message to ${agentId} (${backendRefusalCode(error) ?? error?.code ?? "request_failed"}); ` +
        `delivery is uncertain and was not retried. ${readFirst()}`, { deliveryState: OUTCOME_UNKNOWN, cause: error }) }));
  }
  // A send with this key before the backend had deliver_input may have queued
  // the message under the second ID this client gave it. It goes in 0.4.0.
  const queuedEarlier = givenKey === undefined ? null : await kept(ids.queued);
  if (queuedEarlier) return input(queuedEarlier);
  if (beforeWrite) await beforeFirstWrite(`${ids.direct.clientMessageId}-queued`, await currentTail());
  const outcome = await deliverInput(call, { schemaVersion: 1, interactionSessionId, ...ids.direct, input: text,
    requestedAtMs: now() }, { pause, checking });
  if (outcome.refused === "agent_conversation_conflict") throw keyConflict();
  if (outcome.uncertain) {
    throw new SendFailure("chat_input_uncertain", `Dure could not confirm yet that ${agentId} has the message. ` +
      (uncertainNext?.() ?? `Send it again with --idempotency-key ${idempotencyKey} to check: the same key never ` +
        "delivers it twice."), { deliveryState: OUTCOME_UNKNOWN, cause: outcome.error });
  }
  return input(outcome);
}

/** Delivers the input to a backend without `deliver_input`, where this client
 * decides between the running turn, a new one and the queue
 * (contracts/agent-input-delivery.mjs). It goes in 0.4.0. */
async function deliverToOlderBackend({ call, kept, currentTail, beforeFirstWrite, ids, text, interactionSessionId, now,
  runtime, unconfirmed }) {
  // A read after a write that may have delivered it leaves the outcome unknown.
  const readAfterWrite = async (operation, body) => {
    try {
      return await call(operation, body);
    } catch (error) {
      throw unconfirmed(error);
    }
  };
  const queuedEarlier = await kept(ids.queued);
  if (queuedEarlier) return queuedEarlier;

  const write = async (operation, turnId, messageIds, kind) => {
    const intent = {
      schemaVersion: 1, interactionSessionId, runtime, turnId,
      clientMessageId: messageIds.clientMessageId, input: text, requestedAtMs: now(),
    };
    try {
      const receipt = (await call(operation, intent))?.receipt;
      if (receipt?.intent?.interactionSessionId !== interactionSessionId || receipt.intent.input !== text ||
          receipt.intent.turnId !== turnId) return { uncertain: true };
      return delivery({ kind, receipt }, messageIds);
    } catch (error) {
      const code = backendRefusalCode(error);
      if (REFUSALS.has(code) || isTurnBoundaryRefusal(code)) return { refused: code, error };
      throw unconfirmed(error);
    }
  };
  let outcome = await kept(ids.direct);
  if (!outcome) {
    const tail = await currentTail();
    await beforeFirstWrite(ids.queued.clientMessageId, tail);
    const activeTurnId = tail.activeTurn?.turnId;
    outcome = isDureDomainIdV1(activeTurnId)
      ? await write(STEER_TURN, activeTurnId, ids.direct, "turn")
      : await write(START_TURN, ids.direct.turnId, ids.direct, "turn");
  }
  // The store excludes a turn and a queue entry under the same message ID.
  // A concurrent retry can win even between our last read and the enqueue.
  const enqueue = async (messageIds) => {
    const queued = await write(ENQUEUE_TURN, messageIds.turnId, messageIds, "queued");
    return queued.refused === "agent_conversation_conflict"
      ? (await kept(messageIds, readAfterWrite)) ?? queued : queued;
  };
  // The turn-boundary rule asks for evidence when the write may have
  // landed. Otherwise a fresh lookup only checks for a concurrent sender.
  let observed;
  const inspect = () => observed ??= kept(ids.direct, readAfterWrite);
  return settleAgentInput(outcome, {
    kept: inspect,
    enqueue: async () => {
      const recorded = await (observed ?? kept(ids.direct));
      if (!recorded) return enqueue(ids.direct);
      // Only a recorded failed steer may use a second ID.
      return settleAgentInput(recorded, { kept: inspect, enqueue: () => enqueue(ids.queued) });
    },
  });
}
