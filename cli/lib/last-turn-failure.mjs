import { conversationRequest, inspectConversation, readConversationTail } from "./chat-input.mjs";
import { agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { sessionAgentState } from "./session-runtime-projection.mjs";
import { collectSessionQuery } from "./session-query.mjs";

// The last turn of an Agent, when it failed. A command that restarts an
// Agent keeps its conversation but never sends a failed turn's work again, so
// nothing runs until someone does (#2676). Such a command says so with these
// lines. Reading sends nothing.

/** Why a Chat agent's last turn failed, as its conversation keeps it, also
 * while its runtime is stopped. */
async function chatFailure({ agentId, backend, requestBackend }) {
  const call = conversationRequest({ backend, requestBackend });
  const binding = await inspectConversation(call, agentId);
  const tail = binding && await readConversationTail(call, binding.interactionSessionId);
  return tail?.latestFailure?.reason;
}

/** Why a Terminal agent's last turn failed, as the Host of its Session says.
 * Only a Session that runs has one. */
async function terminalFailure({ observation, backend, requestBackend }) {
  const session = agentRuntimeTerminalSession(observation);
  if (!session) return undefined;
  const shown = await collectSessionQuery({ action: "show", ...session, backend, requestBackend });
  return shown.session && sessionAgentState(shown.session)?.turnFailure;
}

const READ_FAILURE = { structured_protocol: chatFailure, native_cli: terminalFailure };

/** `{ reason }` when the last turn of the Agent `observation` shows failed, in
 * the mode it runs in or was stopped in. Undefined when it did not, or when
 * nothing could say: what a caller is about to do never depends on it. */
export async function readLastTurnFailure({ interactionProfile, ...scope }) {
  try {
    const reason = await READ_FAILURE[interactionProfile](scope);
    return typeof reason === "string" && reason ? { reason } : undefined;
  } catch {
    return undefined;
  }
}

/** How a turn ended, by the reason its provider's adapter recorded. Claude
 * reports its 5-hour, weekly and per-model limits as rate_limit. */
const ENDED = new Map([
  ["usage_limit", "stopped at its provider's limit"],
  ["rate_limit", "stopped at its provider's limit"],
  ["authentication_failed", "failed at sign-in"],
  ["context_window_exceeded", "ran out of context"],
  ["provider_error", "failed on a provider error"],
  ["runtime_replaced", "was cut off when its session was replaced"],
]);

/** The conversation still has the failed turn's prompt, so this is enough. */
const CONTINUE_TEXT = "Your last turn failed before it finished; continue where you left off.";

/** Text lines for a switch of an Agent whose last turn failed: that its work
 * is not sent again, and the command that continues it. Empty when there is
 * no such failure. `reference` is the Agent as runReference names it. */
export function formatTurnNotResent(failure, { selector, backendId }) {
  return failure ? [
    `Its last turn ${ENDED.get(failure.reason) ?? "failed"}, and the switch does not send it again.`,
    `Continue it on the new account: ${dureCommandLine(["send", ...(backendId ? ["--backend", backendId] : []),
      selector, CONTINUE_TEXT])}`,
  ] : [];
}
