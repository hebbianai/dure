import { createHash, randomUUID } from "node:crypto";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";

// Input to a Chat agent through the backend that owns its conversation, for a
// sender the app does not carry: a backend with no app, or an Agent the app
// does not list. It follows the conversation's own rules, as the phone hub
// does: a new turn while none runs, the running turn otherwise, and the
// conversation's queue when its provider cannot take input mid-turn or has
// exited (queued input makes the backend start it again). The queue also
// takes input that meets a turn boundary, as the backend's own input to an
// agent does (deliver_input): a turn can start or end between the read that
// chose a new turn or the running one and the write. Only a receipt the
// backend returns counts as delivered; a Chat runtime's terminal never does.

const INSPECT = "agent_conversation.inspect";
export const INSPECT_INPUT = "agent_conversation.inspect_input";
export const READ = "agent_conversation.read";
export const READ_CAPABILITY = "agent_conversation.read.v7";
const START_TURN = "agent_conversation.start_turn";
const STEER_TURN = "agent_conversation.steer_turn";
const ENQUEUE_TURN = "agent_conversation.enqueue_turn";
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;

/** Refusals after which the conversation queues the input instead, when it
 * kept nothing of the write (or, on an older backend, only the steer it
 * refused): the provider has no mid-turn channel, it exited and the backend
 * starts it again for queued input, or the turn the write was aimed at
 * changed (one started, or the running one ended). */
const QUEUE_AFTER = new Set(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable",
  "agent_conversation_conflict"]);

/** Refusals of a new turn or a steer that may come after the conversation
 * recorded it: a conflict mostly comes before, but can come after the
 * provider took the input, and the provider's own refusal is recorded. What
 * the conversation keeps under the input's ID then says what became of it. */
const MAY_FOLLOW_RECORD = new Set(["agent_conversation_conflict", "agent_conversation_provider_failed"]);

/** The backend's own refusals of a write. Apart from MAY_FOLLOW_RECORD, it
 * did nothing, so the same send may be repeated. Any other failure of a write
 * may have delivered it. */
const REFUSALS = new Set([...QUEUE_AFTER, ...MAY_FOLLOW_RECORD, "agent_conversation_not_found",
  "agent_conversation_request_invalid", "recovering", "backend_busy"]);

export class ChatInputError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "ChatInputError";
    this.code = code;
  }
}

/** A request to the backend that owns a conversation, as every read and
 * write of one makes it: `(operation, body, capability?)` → its result. */
export function conversationRequest({ backend, requestBackend = performBackendProfileRequest, deadlineMs, signal }) {
  return async (operation, body, capability = operation) => (await requestBackend(backend.profile, {
    requestId: randomUUID(), operation, requiredCapabilities: [capability], body,
  }, { ...backend.transportOptions, maxResponseBytes: MAX_RESPONSE_BYTES,
    ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal === undefined ? {} : { signal }) })).result;
}

function remoteCode(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_remote_error"
    ? error.details?.code
    : undefined;
}

/** The input's IDs, the same for every send with the same idempotency key, so
 * a repeated send finds the first one instead of sending it again. A message
 * the conversation queues because its provider would not take it now has IDs
 * of its own: the refused attempt keeps the first ones. */
export function chatInputIds(idempotencyKey) {
  const key = createHash("sha256").update(idempotencyKey).digest("hex").slice(0, 32);
  return {
    direct: { messageId: `dure-send-${key}`, turnId: `dure-send-turn-${key}` },
    queued: { messageId: `dure-send-queued-${key}`, turnId: `dure-send-queued-turn-${key}` },
  };
}

/** Whether the conversation queues the message instead: it kept nothing of
 * a write refused for a reason in QUEUE_AFTER, or kept it only as a steer
 * its provider refused (now or when an earlier send with the same key
 * tried), which stays in the timeline without reaching the agent. */
function queuesInstead(outcome) {
  return QUEUE_AFTER.has(outcome.refused) || (outcome.failed === true && outcome.steered === true);
}

function validBinding(binding, agentId) {
  return record(binding) && binding.schemaVersion === 1 && binding.agentId === agentId &&
    isDureDomainIdV1(binding.interactionSessionId) && record(binding.runtime) &&
    isDureDomainIdV1(binding.runtime.runtimeGeneration) && isDureDomainIdV1(binding.runtime.providerEpoch);
}

/** What the backend's receipt for one input says became of it, with the ID
 * the conversation keeps it under. A turn the provider has not confirmed is
 * not reported as sent. */
function delivery(input, { messageId, turnId }) {
  const receipt = input?.receipt;
  if (receipt?.intent?.clientMessageId !== messageId) return { uncertain: true };
  if (input.kind === "queued") {
    return ["queued", "dispatched"].includes(receipt.state) ? { delivery: "queued", inputId: messageId } : { uncertain: true };
  }
  if (receipt.state === "failed") {
    return { failed: true, steered: receipt.intent.turnId !== turnId, providerReceipt: receipt.providerReceipt };
  }
  if (receipt.state !== "accepted") return { uncertain: true };
  return { delivery: receipt.intent.turnId === turnId ? "sent" : "steered", inputId: messageId };
}

export function providerFailure(providerReceipt) {
  const code = typeof providerReceipt?.errorCode === "string" ? providerReceipt.errorCode : null;
  const detail = typeof providerReceipt?.errorDetail === "string" ? providerReceipt.errorDetail : null;
  return [code, detail].filter(Boolean).join(": ") || "no reason given";
}

/**
 * Sends `text` as one submitted message to `agentId`'s conversation on
 * `backend`. Returns the input as `dure send` reports it, with a
 * `structured_chat` receipt whose delivery is sent, steered or queued and
 * whose inputId is the client message ID the conversation keeps it under.
 * Throws only ChatInputError, when nothing was sent or the outcome is
 * unknown; the message says which, and a send with the same idempotency key
 * is never delivered twice. `beforeWrite({ interactionSessionId, cursor,
 * activeTurn })` runs once before a new key's first write, with the cursor
 * the conversation's timeline ends at then and the turn running then, if
 * any; what it throws sends nothing.
 * `uncertainNext()` says what to do when the outcome is unknown.
 * `expectedInteractionSessionId`, the conversation the app's Agent list
 * shows, sends nothing when the agent's conversation is another one now.
 */
export async function sendChatInput({
  agentId, text, idempotencyKey, backend, requestBackend = performBackendProfileRequest, now = Date.now,
  expectedInteractionSessionId, beforeWrite = () => {},
  uncertainNext = () => `Read it with dure transcript ${agentId} before sending again with --idempotency-key ${idempotencyKey}.`,
}) {
  const call = conversationRequest({ backend, requestBackend });
  // Reads come before any write, so a failed one sent nothing.
  const read = async (operation, body, capability) => {
    try {
      return await call(operation, body, capability);
    } catch (error) {
      throw new ChatInputError("chat_conversation_unreadable",
        `Could not read the conversation of ${agentId} (${remoteCode(error) ?? error?.code ?? "request_failed"}). ` +
        "Nothing was sent.");
    }
  };
  const binding = (await read(INSPECT, { schemaVersion: 1, agentId }))?.binding;
  if (!validBinding(binding, agentId)) {
    throw new ChatInputError("chat_conversation_unavailable",
      `${agentId} has no chat conversation on this backend. Nothing was sent.`);
  }
  const { interactionSessionId } = binding;
  if (expectedInteractionSessionId !== undefined && interactionSessionId !== expectedInteractionSessionId) {
    throw new ChatInputError("chat_conversation_changed",
      `The conversation of ${agentId} on its backend is not the one the app's Agent list shows. Nothing was sent; ` +
      "send again once the app lists its current one.");
  }
  const ids = chatInputIds(idempotencyKey);
  const input = (outcome) => {
    if (outcome.refused !== undefined) {
      throw new ChatInputError("chat_input_refused",
        `The backend refused the message to ${agentId} (${outcome.refused}). Nothing was sent.`);
    }
    if (outcome.failed) {
      throw new ChatInputError("chat_input_failed",
        `${agentId} did not take the message (${providerFailure(outcome.providerReceipt)}).`);
    }
    if (outcome.uncertain) {
      throw new ChatInputError("chat_input_uncertain",
        `The backend has not confirmed that ${agentId} took the message; delivery is uncertain and was not retried. ` +
        uncertainNext());
    }
    return {
      agentId, sessionId: interactionSessionId, enter: true, byteLength: Buffer.byteLength(text, "utf8") + 1,
      receipt: { kind: "structured_chat", delivery: outcome.delivery, inputId: outcome.inputId },
    };
  };

  const unconfirmed = (error) => new ChatInputError("chat_input_uncertain",
    `Dure could not confirm the message to ${agentId} (${remoteCode(error) ?? error?.code ?? "request_failed"}); ` +
    `delivery is uncertain and was not retried. ${uncertainNext()}`);
  // A read after a write that may have delivered it leaves the outcome unknown.
  const readAfterWrite = async (operation, body) => {
    try {
      return await call(operation, body);
    } catch (error) {
      throw unconfirmed(error);
    }
  };
  /** What became of the input under `messageIds`, as the conversation keeps
   * it, or null: an earlier send with the same key, or a refused write. */
  const kept = async (messageIds, readInput = read) => {
    const found = (await readInput(INSPECT_INPUT, {
      schemaVersion: 1, interactionSessionId, clientMessageId: messageIds.messageId,
    }))?.input;
    return found ? delivery(found, messageIds) : null;
  };
  const queuedEarlier = await kept(ids.queued);
  if (queuedEarlier) return input(queuedEarlier);

  const write = async (operation, turnId, messageIds, kind) => {
    const intent = {
      schemaVersion: 1, interactionSessionId, runtime: binding.runtime, turnId,
      clientMessageId: messageIds.messageId, input: text, requestedAtMs: now(),
    };
    try {
      return delivery({ kind, receipt: (await call(operation, intent))?.receipt }, messageIds);
    } catch (error) {
      const code = remoteCode(error);
      if (REFUSALS.has(code)) return { refused: code };
      throw unconfirmed(error);
    }
  };
  let outcome = await kept(ids.direct);
  if (!outcome) {
    const tail = (await read(READ, {
      schemaVersion: 1, interactionSessionId, direction: "tail", limit: 1,
    }, READ_CAPABILITY))?.read;
    if (tail?.type !== "page" || !record(tail.page)) {
      throw new ChatInputError("chat_conversation_unavailable",
        `The conversation of ${agentId} changed while it was read. Nothing was sent; send again.`);
    }
    await beforeWrite({ interactionSessionId, cursor: tail.page.finalCursor, activeTurn: tail.page.activeTurn ?? null });
    const activeTurnId = tail.page.activeTurn?.turnId;
    outcome = isDureDomainIdV1(activeTurnId)
      ? await write(STEER_TURN, activeTurnId, ids.direct, "turn")
      : await write(START_TURN, ids.direct.turnId, ids.direct, "turn");
    if (MAY_FOLLOW_RECORD.has(outcome.refused)) outcome = (await kept(ids.direct, readAfterWrite)) ?? outcome;
  }
  if (queuesInstead(outcome)) outcome = await write(ENQUEUE_TURN, ids.queued.turnId, ids.queued, "queued");
  return input(outcome);
}
