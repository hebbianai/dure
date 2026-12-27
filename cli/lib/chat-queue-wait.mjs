import { conversationRequest, readConversationTail } from "./chat-input.mjs";
import { OWN_LOGIN_WORDS, ownLoginWords, preparationCheck, resumeLoginFailure } from "./contracts/agent-login-failures.mjs";
import { observedProviderExit, parkedLaunchReason } from "./contracts/agent-session-exit.mjs";
import { runCommandLine } from "./run-reference.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";

// What a message queued in a Chat agent's conversation waits on when no turn
// will take it up by itself: its agent's own login (#2662), or a provider
// that couldn't restart and needs a Resume (#3846). Its sender hears it from
// `dure wait --message` while the message stays queued
// (chat-input-tracking.mjs), and from `dure send` itself when the backend
// queued the message because the provider is gone (send-unlisted-target.mjs,
// #2954). Both say it in the same words.

/** How much of the conversation's end is read for its newest session
 * lifecycle row, where a provider that cannot restart leaves its reason. */
const TAIL_ROWS = 128;

/**
 * What the queue of the conversation `interactionSessionId` of `agentId`
 * waits on now: `{ login, name, check? }` while the agent waits on its own
 * login, `{ reason: "restart_failed", provider, detail? }` once its provider
 * couldn't restart, else `{}`. The conversation can't name a login: a
 * provider that ended and is being relaunched for the input reads the same.
 * The backend's listing of its Sessions names it beside the Chat's row, which
 * `dure ls` reads; the whole census, as the row may be past its first page.
 * A read that fails says nothing, so this never throws for one.
 */
export async function readQueueWait({ agentId, interactionSessionId }, {
  backend, requestBackend, deadlineMs, signal, listSessions = collectFilteredSessionQuery,
}) {
  const ours = ({ chatRuntime: chat }) =>
    chat?.agentId === agentId && chat.interactionSessionId === interactionSessionId;
  const listed = await listSessions({ action: "list", backend, requestBackend, deadlineMs, signal, prioritized: [] },
    ours).catch(() => null);
  const chat = listed?.kind === "dure.sessions.list" ? listed.sessions.find(ours)?.chatRuntime : undefined;
  const login = resumeLoginFailure(chat?.reasonCode);
  const check = preparationCheck(chat?.reasonCheck);
  if (login) return { login, name: chat.name, ...(check ? { check } : {}) };
  const call = conversationRequest({ backend, requestBackend, deadlineMs, signal });
  const page = await readConversationTail(call, interactionSessionId, TAIL_ROWS).catch(() => undefined);
  const restart = parkedLaunchReason(observedProviderExit(page)?.reason);
  return restart ? { reason: "restart_failed", ...restart } : {};
}

/** What a queued message waits on when no person has to end the wait. */
export const queuedForTurn = (agentId) => `Queued in ${agentId}'s conversation until a turn can take it.`;

/** The same short explanation on a send receipt and while following it. */
export function inputWaitWords(wait) {
  switch (wait?.kind) {
    case "turn": return "Waits for the current turn to finish.";
    case "question": return "Waits for the answer to a question in the conversation.";
    case "permission": return "Waits for someone to approve or deny a permission request.";
    case "earlier": return `Waits for ${wait.count} earlier input${wait.count === 1 ? "" : "s"} to leave the queue.`;
    case "not_taken_up": return "The provider has the message. It hasn't started it yet.";
  }
}

/**
 * What the receipt of a queued message says (#4189): `{ reason, message,
 * follow }`, where `message` says what the message waits for and that it must
 * not be sent again, and `follow` is the command that shows when a turn took
 * it. `wait` is what only a person ends (queueWaitNotice), if anything.
 * `providerGone` says that the agent's provider isn't running, and
 * `dispatched` that a turn already took the message from the queue.
 */
export function queuedReceiptNotice({ wait, inputWait, providerGone, dispatched, agentId, follow }) {
  if (wait) return { ...wait, follow };
  const words = inputWaitWords(inputWait);
  if (words) return { reason: inputWait.kind === "not_taken_up" ? "chat_input_held" : "chat_input_queued",
    message: `${words} Don't send it again.`, follow };
  if (dispatched) {
    return { reason: "chat_input_dispatched", message: `A turn of ${agentId} took it from the queue. Don't send it again.`, follow };
  }
  const waits = providerGone
    ? `Queued in ${agentId}'s conversation until its provider runs again.` : queuedForTurn(agentId);
  return { reason: "chat_input_queued", message: `${waits} Don't send it again.`, follow };
}

/**
 * What a sender is told of `wait` (readQueueWait): `{ reason, message }`,
 * where the message says why the message stays queued and what ends the
 * wait, or undefined when the queue waits on nothing a person must clear.
 * `backendId` names the backend in the command that resumes the agent.
 */
export function queueWaitNotice(wait, { agentId, backendId }) {
  if (wait.reason === "restart_failed") {
    const resume = runCommandLine({ selector: agentId, backendId }, "resume", "--confirm-restart");
    const said = wait.detail ? ` ${wait.provider} said: “${wait.detail}”.` : "";
    return { reason: "restart_failed", message: `${agentId} couldn't restart.${said} ` +
      `The message stays queued; don't send it again. Resume it with: ${resume}` };
  }
  if (Object.hasOwn(OWN_LOGIN_WORDS, wait.login ?? "")) {
    return { reason: "login_required", message: `${wait.name ?? agentId} is waiting for its ` +
      `account to be signed in again, so the message stays queued until it is. ${ownLoginWords(wait.login, wait.check)} ` +
      "Do not resend it: it runs once the agent can." };
  }
  return undefined;
}
