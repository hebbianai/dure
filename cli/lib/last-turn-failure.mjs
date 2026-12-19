import { conversationRequest, inspectConversation, readConversationTail } from "./chat-input.mjs";
import { agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { sessionAgentState, settledStopReason } from "./session-runtime-projection.mjs";
import { collectSessionQuery } from "./session-query.mjs";

// The last turn of an Agent, when it failed. A command that restarts an
// Agent keeps its conversation but never sends a failed turn's work again, so
// nothing runs until someone does (#2676). Such a command says so with these
// lines. Reading sends nothing.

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

/** Text lines for a switch of an Agent whose last turn failed: that its work
 * is not sent again, and the command that continues it. They read the same
 * before the switch, while it waits and after it. Empty without a failure. */
export function formatTurnNotResent(failure) {
  return failure ? [
    `This Agent ${STOPPED.get(failure.reason) ?? "stopped on an error"}, and the switch does not send its last turn again.`,
    ...(failure.continueWith ? [`After the switch, continue it with: ${dureCommandLine(failure.continueWith)}`] : []),
  ] : [];
}
