import { createHash, randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { BACKEND_ADMISSION_REFUSALS, askingAgain, refusedForNow } from "./backend-admission.mjs";
import { AGENT_PERSON_INPUT_CAPABILITY, performBackendProfileRequest, takesPersonInputOrigin } from "./backend-transport.mjs";
import { backendRefusalCode, providerFailureText } from "./backend-transport-error.mjs";
import { agentInputOutcome, DELIVERED, isTurnBoundaryRefusal, settleAgentInput } from "./contracts/agent-input-delivery.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { privateFinding } from "./contracts/start-place.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { chatCommandRefusal } from "./provider-command.mjs";
import { OUTCOME_UNKNOWN, SendFailure } from "./send-failure.mjs";

// Input to a Chat agent through the backend that owns its conversation,
// whether the app lists the agent or not. The backend decides where it goes:
// into the running turn, a new one, or the conversation's queue
// (`agent_conversation.deliver_input`). For a backend without that operation
// deliverToOlderBackend still decides. It goes in 0.4.0. Only a receipt the
// backend returns counts as delivered; a Chat runtime's terminal never does.

const INSPECT = "agent_conversation.inspect";
const INSPECT_INPUT = "agent_conversation.inspect_input";
const INPUT_WAIT = "agent_conversation.inspect_input.wait.v1";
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

/** What the check of a message for a cloud agent refuses, before the backend
 * keeps any of it. */
const NOT_KEPT = ["cloud_task_private", "project_redaction_unreadable"];

/** The refusals of `deliver_input` that follow a look at what the
 * conversation keeps under the input's ID: other text, or nothing and no way
 * to take it now. They say what became of an earlier attempt as well. */
const LOOKED_UP = new Set([...NOT_KEPT, "agent_conversation_conflict", "agent_conversation_runtime_unavailable"]);

/** A request to the backend that owns a conversation, as every read and
 * write of one makes it: `(operation, body, capability?)` → its result. */
export function conversationRequest({ backend, requestBackend = performBackendProfileRequest, deadlineMs, signal, inputOrigin }) {
  return async (operation, body, capability = operation) => {
    const person = inputOrigin === "person" && takesPersonInputOrigin(operation, backend.profile.expected.capabilities);
    return (await requestBackend(backend.profile, {
      requestId: randomUUID(), operation, requiredCapabilities: [capability, ...(person ? [AGENT_PERSON_INPUT_CAPABILITY] : [])], body,
      ...(person ? { inputOrigin: "person" } : {}),
    }, { ...backend.transportOptions, maxResponseBytes: MAX_RESPONSE_BYTES,
      ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal === undefined ? {} : { signal }) })).result;
  };
}

export const supportsInputWait = (backend) => backend.profile.expected?.capabilities?.includes(INPUT_WAIT);

/** A sender only needs the kind and the number ahead. Never pass provider
 * fields or a future kind through to a diagnostic or JSON receipt. */
function inputWait(wait) {
  switch (wait?.kind) {
    case "turn":
    case "question":
    case "permission":
    case "not_taken_up":
      return { kind: wait.kind };
    case "earlier":
      if (Number.isSafeInteger(wait.count) && wait.count > 0) return { kind: wait.kind, count: wait.count };
  }
}

export async function inspectChatInput(call, backend, interactionSessionId, clientMessageId) {
  const waits = supportsInputWait(backend);
  const answer = await call(INSPECT_INPUT, { schemaVersion: 1, interactionSessionId, clientMessageId },
    waits ? INPUT_WAIT : INSPECT_INPUT);
  if (answer?.input) return { inputId: clientMessageId, found: answer.input, wait: waits ? inputWait(answer.wait) : undefined };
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
export async function readConversationTail(call, interactionSessionId, limit = 1) {
  const tail = (rows) => call(READ, {
    schemaVersion: 1, interactionSessionId, direction: "tail", limit: rows,
  }, READ_CAPABILITY);
  // Old messages can fill the transport budget. Keep the newest row,
  // where a provider that cannot restart leaves its reason.
  const { read } = await tail(limit).catch((error) => {
    if (limit > 1 && error.code === "backend_transport_output_limit") return tail(1);
    throw error;
  }) ?? {};
  return read?.type === "page" && record(read.page) ? read.page : undefined;
}

/** Marks input the queue already gave to a turn, which its sender still reports
 * queued: that is where the input went. */
const taken = (input) => (input?.kind === "queued" && input.receipt?.state === "dispatched" ? { dispatched: true } : {});

/** An acknowledgement lost after handing over the input can also be
 * recorded as a failed turn with the provider's unconfirmed code. */
export function unconfirmedTurn(input) {
  return input?.kind === "turn" && (input.receipt?.state === "uncertain" ||
    (input.receipt?.state === "failed" && input.receipt.providerReceipt?.errorCode === "agent_conversation_turn_unconfirmed"));
}

const receiptTimestamps = (receipt) => ({
  ...(Number.isSafeInteger(receipt?.intent?.requestedAtMs) ? { sentAtMs: receipt.intent.requestedAtMs } : {}),
  ...(Number.isSafeInteger(receipt?.updatedAtMs) ? { wokeAtMs: receipt.updatedAtMs } : {}),
});

/** What the backend's receipt for one input says became of it: the
 * provider's reason when it refused the input, and the client message ID
 * the conversation keeps it under when it took it. */
function delivery(input, ids) {
  const receipt = input?.receipt;
  if (unconfirmedTurn(input)) return { uncertain: true };
  if (input?.kind === "queued" && receipt?.state === "canceled") return { withdrawn: true };
  const outcome = agentInputOutcome({ kind: input?.kind, ...receipt }, ids);
  if (outcome.failed) return { ...outcome, providerReceipt: receipt.providerReceipt };
  return outcome.delivery
    ? { ...outcome, inputId: ids.clientMessageId, ...taken(input), ...receiptTimestamps(receipt) }
    : outcome;
}

export function providerFailure(providerReceipt) {
  const code = typeof providerReceipt?.errorCode === "string" ? providerReceipt.errorCode : null;
  const detail = typeof providerReceipt?.errorDetail === "string" ? providerReceipt.errorDetail : null;
  return providerFailureText(code, detail) || "no reason given";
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
  // A turn that ended without its provider's confirmation: asked again under
  // this ID, the backend answers the same. One its provider is still taking
  // can still be confirmed under it.
  const ended = answer.delivery === "unconfirmed" && answer.input.kind === "turn" &&
    (receipt.state === "failed" || receipt.state === "uncertain");
  if (!delivery) return { uncertain: true, ...(ended ? { endedUnconfirmed: true } : {}) };
  // Queued for a provider that isn't running: its sender reports it queued,
  // and reads what the queue waits on (chat-queue-wait.mjs).
  const providerGone = answer.delivery === "relaunching";
  return { delivery, inputId: receipt.intent.clientMessageId, ...(providerGone ? { providerGone } : {}),
    ...taken(answer.input), ...receiptTimestamps(receipt) };
}

/** Has the backend deliver the input. While the backend refuses it for now
 * (refusedForNow), up to the send's existing deadline, or the outcome is
 * unknown, it asks again under the same ID, which looks the input up and never
 * delivers it twice (#3099); `checking` runs once before an uncertain check. A
 * terminal refusal of the first request sent nothing and is the answer. One of
 * a later request says nothing of the first, unless the backend looked the
 * input up (LOOKED_UP). */
async function deliverInput(call, body, { pause, checking, nextPauseMs }) {
  let everUncertain = false;
  let checked = false;
  for (let attempt = 0; ; attempt += 1) {
    let outcome;
    try {
      outcome = delivered(await call(DELIVER_INPUT, body, DELIVER_INPUT_CAPABILITY), body);
    } catch (error) {
      const refused = backendRefusalCode(error);
      if (LOOKED_UP.has(refused)) {
        outcome = { refused, error };
      } else if (refusedForNow(error)) {
        if (!everUncertain && BACKEND_ADMISSION_REFUSALS.has(refused)) {
          outcome = { refused, error, retry: true };
        } else {
          everUncertain = true;
          outcome = { uncertain: true, retrySame: true, error };
        }
      } else if (!everUncertain && attempt === 0 && REFUSALS.has(refused)) {
        outcome = { refused, error };
      } else {
        everUncertain = true;
        outcome = { uncertain: true, error };
      }
    }
    if (outcome.retry) {
      const waitMs = nextPauseMs(attempt, true);
      if (waitMs === null) return { refused: outcome.refused, error: outcome.error };
      await pause(waitMs);
      continue;
    }
    if (!outcome.uncertain) return outcome;
    const waitMs = nextPauseMs(attempt, outcome.retrySame === true);
    if (waitMs === null) return outcome;
    if (!checked) {
      checked = true;
      checking();
    }
    await pause(waitMs);
  }
}

function notSent(code, reason, error, providerId) {
  const refusal = backendRefusalCode(error);
  if (refusal === "cloud_task_private") {
    const cloud = { codex: "Codex Cloud", claude: "Claude's cloud", antigravity: "Antigravity Remote" };
    const name = Object.hasOwn(cloud, providerId) ? cloud[providerId] : "the cloud";
    const lines = (error.details.findings ?? []).map(privateFinding).filter(Boolean).join(", ");
    return new SendFailure(code, `This message wasn't sent to ${name}.${lines ? ` ${lines}.` : ""}` +
      " Change it and send it again. Only a person can send it as it is, in Dure.");
  }
  if (refusal === "project_redaction_unreadable") {
    return new SendFailure(code, "This project's redaction rules can't be read. Nothing was sent. " +
      "Repair or clear them, then send it again.", { cause: error });
  }
  const message = BACKEND_ADMISSION_REFUSALS.has(refusal) || refusedForNow(error)
    ? "The backend is busy or starting. Nothing was sent. Sending again won't deliver it twice."
    : `${reason} (${refusal ?? error?.code ?? "request_failed"}). Nothing was sent.`;
  return new SendFailure(code, message, { cause: error });
}

/**
 * Sends `text` as one submitted message to `agentId`'s conversation on
 * `backend`. Returns the input as `dure send` reports it, with a
 * `structured_chat` receipt whose delivery is sent, steered or queued and
 * whose inputId is the client message ID the conversation keeps it under,
 * with `providerGone` when the backend queued it because the agent's
 * provider isn't running, and with `dispatched` once a turn took it from the
 * queue.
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
  clock = Date.now, expectedInteractionSessionId, beforeWrite, uncertainNext, pause = sleep, inputOrigin,
  checking = () => process.stderr.write(`Checking whether ${agentId} has the message.\n`),
}) {
  const idempotencyKey = givenKey ?? randomUUID();
  const { remainingMs: remainingDeadlineMs, nextPauseMs } = askingAgain({
    deadlineMs: backend.transportOptions?.deadlineMs ?? backend.profile?.deadlineMs, clock });
  const call = (operation, body, capability) => {
    const remaining = remainingDeadlineMs();
    const deadlineMs = remaining === undefined ? undefined : Math.max(1, Math.floor(remaining));
    return conversationRequest({ backend, requestBackend, deadlineMs, inputOrigin })(operation, body, capability);
  };
  // Reads come before any write, so a failed one sent nothing. A transient
  // `retry_same` refusal (backend starting or busy) is retried within the
  // send's existing deadline (#3099).
  const read = async (operation, body, capability) => {
    for (let attempt = 0; ; attempt += 1) {
      try {
        return await call(operation, body, capability);
      } catch (error) {
        const waitMs = refusedForNow(error) ? nextPauseMs(attempt, true) : null;
        if (waitMs === null) {
          throw notSent("chat_conversation_unreadable", `Could not read the conversation of ${agentId}`, error);
        }
        await pause(waitMs);
      }
    }
  };
  const binding = await inspectConversation(read, agentId);
  if (!binding) {
    throw new SendFailure("chat_conversation_unavailable",
      `${agentId} has no chat conversation on this backend. Nothing was sent.`);
  }
  const commandRefusal = chatCommandRefusal(text, binding);
  if (commandRefusal) throw commandRefusal;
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
  /** Whether the agent runs on its backend's machine, by the hint a backend
   * puts beside a read of a cloud agent's conversation. Unknown reads as no. */
  const runsLocally = () => call(READ, { schemaVersion: 1, interactionSessionId, direction: "tail", limit: 1 }, READ_CAPABILITY)
    .then((answer) => answer?.read?.type === "page" && answer.place?.kind !== "cloud", () => false);
  const uncertain = (error, checked = "was not retried", retrySame = false, sendAgain = false) => {
    const code = error ? backendRefusalCode(error) ?? error.code ?? "request_failed" : "its provider has not confirmed it";
    // The conversation shows a message from when it is handed to the
    // provider, so what tells is the agent's answer.
    const read = sendAgain
      ? `Read dure transcript ${agentId} to see whether the agent answered it; the message shows there either way. ` +
        "If it did not, send it again without --idempotency-key: the same key gets this answer again."
      : `Read it with dure transcript ${agentId} before sending again with --idempotency-key ${idempotencyKey}.`;
    const message = retrySame
      ? `The backend is busy or starting (${code}). Dure could not confirm the message to ${agentId}; ` +
        `delivery is uncertain and ${checked}. ${uncertainNext?.() ??
          `Sending again with --idempotency-key ${idempotencyKey} won't deliver it twice.`}`
      : `Dure could not confirm the message to ${agentId} (${code}); ` +
        `delivery is uncertain and ${checked}. ${uncertainNext?.() ?? read}`;
    return new SendFailure("chat_input_uncertain", message, { deliveryState: OUTCOME_UNKNOWN, cause: error });
  };
  const input = (outcome) => {
    if (outcome.refused !== undefined) {
      throw notSent("chat_input_refused", `The backend refused the message to ${agentId}`, outcome.error, binding.providerId);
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
    if (outcome.uncertain) throw uncertain(outcome.error, "was not retried", outcome.retrySame === true);
    return {
      agentId, sessionId: interactionSessionId, enter: true, byteLength: Buffer.byteLength(text, "utf8") + 1,
      receipt: { kind: "structured_chat", delivery: outcome.delivery, inputId: outcome.inputId },
      ...(outcome.sentAtMs !== undefined ? { sentAtMs: outcome.sentAtMs } : {}),
      ...(outcome.wokeAtMs !== undefined ? { wokeAtMs: outcome.wokeAtMs } : {}),
      ...(outcome.providerGone ? { providerGone: true } : {}),
      ...(outcome.dispatched ? { dispatched: true } : {}),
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
      interactionSessionId, now, runtime: binding.runtime, unconfirmed: uncertain }));
  }
  // A send with this key before the backend had deliver_input may have queued
  // the message under the second ID this client gave it. It goes in 0.4.0.
  const queuedEarlier = givenKey === undefined ? null : await kept(ids.queued);
  if (queuedEarlier) return input(queuedEarlier);
  if (beforeWrite) await beforeFirstWrite(`${ids.direct.clientMessageId}-queued`, await currentTail());
  const outcome = await deliverInput(call, { schemaVersion: 1, interactionSessionId, ...ids.direct, input: text,
    requestedAtMs: now() }, { pause, checking, nextPauseMs });
  if (outcome.refused === "agent_conversation_conflict") throw keyConflict();
  if (outcome.uncertain) {
    // A cloud may hold a message this conversation does not show, so a cloud
    // agent keeps the advice it had (#4205, #4324). A tracked send says
    // where to read what became of it.
    const sendAgain = outcome.endedUnconfirmed === true && !uncertainNext && await runsLocally();
    throw uncertain(outcome.error, "stayed so when Dure checked", outcome.retrySame === true, sendAgain);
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
      if (NOT_KEPT.includes(code) || REFUSALS.has(code) || isTurnBoundaryRefusal(code)) return { refused: code, error };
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
