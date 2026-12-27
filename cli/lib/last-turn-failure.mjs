import { conversationRequest, inspectConversation, readConversationTail } from "./chat-input.mjs";
import { agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { sessionAgentState, settledStopReason } from "./session-runtime-projection.mjs";
import { collectSessionQuery } from "./session-query.mjs";

// The last turn of an Agent, when it failed. A command that restarts an
// Agent keeps its conversation but does not send a failed turn's work again,
// so nothing runs until someone does (#2676). The exception is a switch that
// moves an Agent its account stopped to another account: the backend tells
// the new session or Chat to continue, and its receipt says so (#2790). Such
// a command says which with these lines. Reading sends nothing.

/** The longest one read may hold up the command that asks. */
const READ_DEADLINE_MS = 5_000;

/** Why a Chat agent's last turn failed, as its conversation keeps it, also
 * while its runtime is stopped. */
async function chatFailure({ agentId, ...request }) {
  const call = conversationRequest(request);
  const binding = await inspectConversation(call, agentId);
  const tail = binding && await readConversationTail(call, binding.interactionSessionId);
  return tail?.latestFailure?.reason;
}

/** Why a Terminal agent's last turn failed, as the Host of its Session says.
 * Only a Session that runs has one. */
async function terminalFailure({ observation, ...request }) {
  const session = agentRuntimeTerminalSession(observation);
  if (!session) return undefined;
  const shown = await collectSessionQuery({ action: "show", ...session, ...request });
  return settledStopReason(shown.session && sessionAgentState(shown.session));
}

/** Whether the terminal session `observation` shows has ended for good. False
 * also for a Chat, while a restart of it is under way, and when nothing could
 * say. */
export async function terminalSessionEnded({ observation, ...request }) {
  const session = agentRuntimeTerminalSession(observation);
  if (!session || observation.pendingNativeRehost) return false;
  try {
    const shown = await collectSessionQuery({ action: "show", ...session, ...request, deadlineMs: READ_DEADLINE_MS });
    return shown.session?.liveness?.state === "exited";
  } catch {
    return false;
  }
}

const READ_FAILURE = { structured_protocol: chatFailure, native_cli: terminalFailure };

/** Where an Agent stopped, by the reason its provider's adapter recorded.
 * Claude reports its 5-hour, weekly and per-model limits as rate_limit. */
const STOPPED = new Map([
  ["usage_limit", "stopped at its provider's limit"],
  ["rate_limit", "stopped at its provider's limit"],
  ["authentication_failed", "stopped at its sign-in"],
  ["context_window_exceeded", "ran out of context"],
  ["provider_error", "stopped on a provider error"],
  ["runtime_replaced", "was cut off when its session was replaced"],
]);

/** The stops another account can go on from. A switch that moves an Agent
 * stopped so to another account tells its new session to continue; its
 * receipt says whether it did. */
const ACCOUNT_STOPS = new Set(["usage_limit", "rate_limit", "authentication_failed"]);

/** The conversation still has the prompt of a turn that failed, so this is
 * enough. It also holds for an Agent stopped at its sign-in with no turn cut
 * off (settledStopReason). */
const CONTINUE_TEXT = "You were stopped before you could go on; continue any work you have not finished.";

/** The command that continues the Agent's work. It takes the Agent's ID: a
 * name can select another Agent once a backend is named, and a Session ID
 * ends with the switch. The backend it names takes the message without the
 * app. A conversation that is full fails the same way again, so there is no
 * command for it. */
const continueWith = (reason, agentId, { profile }) => reason === "context_window_exceeded" ? {} :
  { continueWith: ["send", "--backend", profile.id, agentId, CONTINUE_TEXT] };

/** How the last turn of the Agent that `observation` shows failed, read in the
 * mode it runs in or was stopped in: `{ reason, continueWith }`, with a null
 * reason when its provider named none, and the dure command that continues the
 * work on `backend`. Undefined when the turn did not fail, or when nothing
 * could say: what a caller is about to do never depends on it. */
export async function readLastTurnFailure({ agentId, interactionProfile, observation, backend, requestBackend, signal }) {
  try {
    const reason = await READ_FAILURE[interactionProfile]({ agentId, observation, backend, requestBackend, signal,
      deadlineMs: READ_DEADLINE_MS });
    return reason === undefined ? undefined : { reason, ...continueWith(reason, agentId, backend) };
  } catch {
    return undefined;
  }
}

/** The `lastTurnFailure` of a switch of `agentId` on `backend` that landed,
 * as part of its report: `{ reason, continued: true, continueWith }` when the
 * receipt names the turn the backend told the new session to continue, the
 * command for a session that does not go on; else what was read before
 * (`undone`). */
export function landedTurnFailure(undone, receipt, { agentId, backend }) {
  const reason = receipt?.continuesTurnStoppedBy;
  return typeof reason === "string"
    ? { lastTurnFailure: { reason, continued: true, ...continueWith(reason, agentId, backend) } }
    : undone;
}

/** Text lines for a switch of an Agent whose last turn failed: whether the
 * new session was told to continue it, and the command that does. Before a
 * switch lands (`ahead`), only the backend knows whether it tells the new
 * session, so the command is offered for when it does not. Empty without a
 * failure. */
export function formatLastTurnFailure(failure, { ahead = false } = {}) {
  if (!failure) return [];
  const stopped = `This Agent ${STOPPED.get(failure.reason) ?? "stopped on an error"}`;
  const command = failure.continueWith ? dureCommandLine(failure.continueWith) : null;
  if (failure.continued) {
    return [`${stopped}, and the switch told its new session to continue its work.`,
      ...(command ? [`If it does not go on, continue it with: ${command}`] : [])];
  }
  if (ahead && command && ACCOUNT_STOPS.has(failure.reason)) {
    return [`${stopped}.`, `If the switch does not tell its new session to continue, continue it with: ${command}`];
  }
  return [`${stopped}, and the switch does not send its last turn again.`,
    ...(command ? [`After the switch, continue it with: ${command}`] : [])];
}
