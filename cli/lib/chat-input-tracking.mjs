import fs from "node:fs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  INSPECT_INPUT, READ, READ_CAPABILITY, conversationRequest, providerFailure, readConversationTail, sendChatInput,
} from "./chat-input.mjs";
import { OWN_LOGIN_WORDS, ownLoginWords, preparationCheck, resumeLoginFailure } from "./contracts/agent-login-failures.mjs";
import { observedProviderExit, parkedLaunchReason } from "./contracts/agent-session-exit.mjs";
import { runCommandLine } from "./run-reference.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { OUTCOME_UNKNOWN, SendFailure } from "./send-failure.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";
import { CHAT_INPUT_TRACKING, MESSAGE_NOT_STORED, writeMessageTracking } from "./tracked-message.mjs";

// `dure send --track` to a Chat agent and `dure wait --message` on its
// receipt (#1833). The tracked message is the agent's conversation input,
// sent as chat-input.mjs sends any. Its private tracking file keeps what
// reads it again: the conversation, the input's IDs and the timeline cursor
// before it. A read follows the input from the conversation's queue into a
// turn, then the provider's prompt_state evidence on it
// (contracts/agent-prompt-take-up.mjs) until a turn takes it up, or says that
// the queue or the provider dropped it.

/** How long after a prompt reached its provider a read still waits for the
 * provider to say it holds it: Claude's driver says so once it has held a
 * prompt for a second (PROMPT_WAITING_AFTER_MS), and a prompt it takes up at
 * once gets no evidence at all. */
export const PROMPT_HOLD_SETTLE_MS = 3_000;

/** How often a read of a queued input looks again at whether its agent waits
 * on its own login: the backend's listing of its Sessions, a larger read than
 * the input's. */
export const LOGIN_CHECK_MS = 10_000;

const PAGE_ROWS = 128;
const TURN_ENDS = new Set(["turn_completed", "turn_failed", "turn_canceled"]);

/**
 * Sends `text` to `agentId`'s conversation as chat-input.mjs does, after
 * keeping its tracking file. Returns the input with the file as the
 * receipt's receiptPath. A message that was not sent leaves no file; one
 * whose outcome is unknown keeps it, and the error says to read it there.
 * `expectedInteractionSessionId` fences the conversation as sendChatInput's does.
 */
export async function sendTrackedChatInput({
  agentId, text, backend, requestBackend = performBackendProfileRequest, environment = process.env, now = Date.now,
  expectedInteractionSessionId, pause, checking, inputOrigin,
}) {
  let receiptPath;
  const beforeWrite = ({ interactionSessionId, messageIds, cursor, activeTurn }) => {
    if (!record(cursor) || typeof cursor.epoch !== "string" || !Number.isSafeInteger(cursor.sequence)) {
      throw new SendFailure("chat_conversation_unavailable",
        `The conversation of ${agentId} did not say where it ends, so the message could not be tracked. Nothing was sent.`);
    }
    // A steer joins the turn running now, whose end its provider names by
    // that turn's own prompt.
    const runningTurn = isDureDomainIdV1(activeTurn?.turnId) && isDureDomainIdV1(activeTurn.clientMessageId)
      ? { turnId: activeTurn.turnId, clientMessageId: activeTurn.clientMessageId } : null;
    receiptPath = writeMessageTracking({ environment, name: messageIds.direct, value: {
      apiVersion: CHAT_INPUT_TRACKING, backendId: backend.profile.id, agentId, interactionSessionId,
      messageIds, cursor, runningTurn, sentAtMs: now() } });
  };
  const uncertainNext = () =>
    `Read what became of it with dure wait --message ${JSON.stringify(receiptPath)} --timeout 0 --json, and do not resend.`;
  try {
    const input = await sendChatInput({ agentId, text, backend, requestBackend, now, beforeWrite,
      uncertainNext, expectedInteractionSessionId, pause, checking, inputOrigin });
    return { ...input, receipt: { ...input.receipt, receiptPath } };
  } catch (error) {
    // Input whose outcome is unknown keeps its file, which says where to read it.
    if (receiptPath && error?.deliveryState === OUTCOME_UNKNOWN) throw Object.assign(error, { receiptPath });
    if (receiptPath) fs.rmSync(receiptPath, { force: true });
    throw error;
  }
}

/** The input the tracking file names, as inspect_input answers it: queued
 * under the IDs of its own when its provider would not take it then, else
 * under the first ones. */
async function trackedInput(call, tracking) {
  for (const inputId of [tracking.messageIds.queued, tracking.messageIds.direct]) {
    const found = (await call(INSPECT_INPUT, {
      schemaVersion: 1, interactionSessionId: tracking.interactionSessionId, clientMessageId: inputId,
    }))?.input;
    if (found) return { inputId, found };
  }
  return null;
}

/**
 * A reader of one tracked Chat input for `dure wait --message`: each call
 * reports `{ receipt }` with its state now (see chatInputOutcome). It
 * reads the timeline to its end, and remembers where, so each call reads
 * only newer rows while following the same input ID.
 */
export function chatInputObserver(tracking, {
  requestBackend = performBackendProfileRequest, now = Date.now, listSessions = collectFilteredSessionQuery,
} = {}) {
  let cursor;
  let lastStart;
  let turn;
  const turnFor = (inputId, turnId) => ({
    inputId, turnId, prompt: lastStart?.turnId === turnId ? lastStart?.clientMessageId : inputId,
  });
  let promptState;
  let turnEnd;
  let reachedAtMs;
  let queueReadAtMs;
  // A queued input whose agent waits on its own login runs only once someone
  // signs in again (#2662). Its conversation can't say so: a provider that
  // ended and is being relaunched for the input reads the same. The backend's
  // listing names that login beside the Chat's row, which `dure ls` reads; the
  // whole census, as the row may be past its first page.
  const ours = ({ chatRuntime: chat }) =>
    chat?.agentId === tracking.agentId && chat.interactionSessionId === tracking.interactionSessionId;
  const queueWait = async (call, { backend, deadlineMs, signal }) => {
    if (queueReadAtMs !== undefined && now() - queueReadAtMs < LOGIN_CHECK_MS) return {};
    queueReadAtMs = now();
    const listed = await listSessions({ action: "list", backend, requestBackend, deadlineMs, signal, prioritized: [] },
      ours).catch(() => null);
    const chat = listed?.kind === "dure.sessions.list" ? listed.sessions.find(ours)?.chatRuntime : undefined;
    const login = resumeLoginFailure(chat?.reasonCode);
    const check = preparationCheck(chat?.reasonCheck);
    if (login) return { login, name: chat.name, ...(check ? { check } : {}) };
    const page = await readConversationTail(call, tracking.interactionSessionId, PAGE_ROWS).catch(() => undefined);
    const restart = parkedLaunchReason(observedProviderExit(page)?.reason);
    return restart ? { reason: "restart_failed", ...restart } : {};
  };
  return async ({ backend, deadlineMs, signal }) => {
    if (backend.profile.id !== tracking.backendId) throw new Error("Message receipt belongs to a different backend.");
    const call = conversationRequest({ backend, requestBackend, deadlineMs, signal });
    const tracked = await trackedInput(call, tracking);
    if (!tracked) {
      throw Object.assign(new Error("The conversation has no input for this receipt: it was not stored and will not be delivered."),
        { code: MESSAGE_NOT_STORED });
    }
    const { inputId, found } = tracked;
    const { receipt } = found;
    // A refusal can queue a fallback while reading the previous ID. Its
    // prompt and end may already be behind the cursor when we switch.
    if (turn?.inputId !== inputId) {
      cursor = tracking.cursor;
      lastStart = tracking.runningTurn;
      turn = turnFor(inputId, receipt?.intent?.turnId);
      promptState = undefined;
      turnEnd = undefined;
      reachedAtMs = undefined;
    }
    const report = (state, details = {}) => ({ receipt: { kind: "chat_input", agentId: tracking.agentId,
      interactionSessionId: tracking.interactionSessionId, inputId, turnId: turn.turnId ?? null, state,
      ...details } });
    if (found.kind === "queued" && receipt?.state === "queued") {
      return report("queued", await queueWait(call, { backend, deadlineMs, signal }));
    }
    if (found.kind === "queued" && receipt?.state === "canceled") return report("dropped", { reason: "queue_canceled" });
    if (found.kind === "turn" && receipt?.state === "failed") {
      return report("dropped", { reason: "provider_refused", detail: providerFailure(receipt.providerReceipt) });
    }
    if (found.kind === "turn" && receipt?.state === "prepared") return report("reaching");
    const reached = found.kind === "queued" ? receipt?.state === "dispatched" : receipt?.state === "accepted";
    if (!reached) return report("uncertain");
    // What the timeline says of the prompt and its turn since the tracked
    // cursor. A provider names the end of a turn by the turn's own prompt:
    // the input itself, unless it was steered into the turn running then.
    let activeTurn;
    for (;;) {
      const read = (await call(READ, {
        schemaVersion: 1, interactionSessionId: tracking.interactionSessionId, direction: "after", cursor,
        limit: PAGE_ROWS,
      }, READ_CAPABILITY))?.read;
      if (read?.type === "reset") return report("replaced");
      if (read?.type !== "page" || !record(read.page) || !Array.isArray(read.page.rows)) {
        throw Object.assign(new Error("The conversation's timeline answer is invalid."), { code: "wait_observation_failed" });
      }
      for (const row of read.page.rows) {
        const { item } = row;
        // The user row names the steer target, which may have started
        // after send. Its provider names the end by the original prompt.
        if (item?.body?.type === "lifecycle" && item.body.state === "turn_started") {
          lastStart = { turnId: item.turnId, clientMessageId: item.clientMessageId };
        }
        if (item?.clientMessageId === inputId && item.body?.type === "message" && item.body.role === "user" &&
            isDureDomainIdV1(item.turnId)) {
          turn = turnFor(inputId, item.turnId);
        }
        if (item?.clientMessageId === inputId && item.body?.type === "provider_evidence" &&
            item.body.kind === "prompt_state") promptState = item.body.value?.state;
        if ((item?.turnId === turn.turnId || item?.clientMessageId === turn.prompt) && item.body?.type === "lifecycle" &&
            TURN_ENDS.has(item.body.state)) turnEnd = item.body.state;
        cursor = row.cursor;
      }
      activeTurn = read.page.activeTurn;
      if (!read.page.hasMore || read.page.rows.length === 0) break;
    }
    if (promptState === "started") return report("taken_up");
    if (promptState === "canceled") return report("dropped", { reason: "provider_dropped" });
    // A dispatched steer is journaled before the provider takes it. Until
    // inspection confirms the target turn, silence cannot prove acceptance.
    // A refusal may have queued its fallback since the first lookup.
    if (found.kind === "queued" && turn.turnId !== receipt.intent.turnId && promptState !== "waiting") {
      const latest = await trackedInput(call, tracking);
      if (latest?.inputId !== inputId) return report("reaching");
      if (latest.found.receipt?.intent?.turnId !== turn.turnId) {
        return report(turnEnd || activeTurn?.turnId !== turn.turnId ? "uncertain" : "reaching");
      }
    }
    // A prompt whose turn ended waits for nothing (agent-prompt-take-up.mjs):
    // a turn completes only once its provider took up every prompt it held,
    // and one that failed or stopped says nothing more of them.
    if (turnEnd || activeTurn?.turnId !== turn.turnId) {
      return turnEnd === "turn_completed" && promptState !== "waiting" ? report("taken_up")
        : report("turn_ended", { turnEnd: turnEnd ?? null });
    }
    if (promptState === "waiting") return report("held");
    // The provider has it and has not said it holds it. Input sent straight
    // to the provider reached it when it was sent; queued input when this
    // wait first saw its turn start.
    const since = found.kind === "turn" ? tracking.sentAtMs : (reachedAtMs ??= now());
    return report(now() - since >= PROMPT_HOLD_SETTLE_MS ? "taken_up" : "reached");
  };
}

const DROPPED = {
  queue_canceled: "Its conversation's queue dropped it before a turn took it up.",
  provider_dropped: "The agent's provider dropped it without taking it up.",
};

/**
 * What `dure wait --message` makes of one chat input observation:
 * `{ completed: true }` once a turn took it up, `{ failed | unknown:
 * [code, message] }` when no turn will, and otherwise `{ diagnostic }`.
 */
export function chatInputOutcome(observation, { agentId, backendId }) {
  if (observation.state === "queued" && observation.reason === "restart_failed") {
    const resume = runCommandLine({ selector: agentId, backendId }, "resume", "--confirm-restart");
    const said = observation.detail ? ` ${observation.provider} said: “${observation.detail}”.` : "";
    return { unknown: ["wait_response_attention_required", `${agentId} couldn't restart.${said} ` +
      `The message stays queued; don't send it again. Resume it with: ${resume}`] };
  }
  if (observation.state === "queued" && Object.hasOwn(OWN_LOGIN_WORDS, observation.login ?? "")) {
    return { unknown: ["wait_response_attention_required", `${observation.name ?? agentId} is waiting for its ` +
      `account to be signed in again, so the message stays queued until it is. ${ownLoginWords(observation.login, observation.check)} ` +
      "Do not resend it: it runs once the agent can."] };
  }
  switch (observation.state) {
    case "taken_up":
      return { completed: true };
    case "dropped":
      return { failed: ["wait_message_dropped", DROPPED[observation.reason] ??
        `The agent's provider refused it (${observation.detail}).`] };
    case "turn_ended":
      return { unknown: ["wait_message_turn_ended", `The turn it joined ended${observation.turnEnd === "turn_failed"
        ? " failed" : observation.turnEnd === "turn_canceled" ? " canceled" : ""} before Dure saw it taken up. ` +
        `Read the conversation with dure transcript ${agentId} to see whether the agent answered it before sending it again.`] };
    case "replaced":
      return { unknown: ["wait_generation_changed",
        "The agent's conversation was replaced; what became of the message is not known. Do not resend."] };
    case "uncertain":
      return { unknown: ["wait_message_uncertain", "The backend has not confirmed that the agent's provider has it. " +
        `Read the conversation with dure transcript ${agentId}; do not resend.`] };
    default:
      return { diagnostic: { reason: `chat_input_${observation.state}`, message: {
        queued: `Queued in ${agentId}'s conversation until its current turn ends.`,
        reaching: `Being handed to ${agentId}'s provider.`,
        held: `${agentId}'s provider has it and holds it behind other work, such as a long tool call.`,
        reached: `${agentId}'s provider has it; Dure has not seen a turn take it up yet.`,
      }[observation.state] } };
  }
}
