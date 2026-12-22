import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";

/** Whether the session can send its latest failed turn's message again, at
 * the person's press: the store kept that message, this failure's was not
 * sent again yet, nothing runs or waits in the conversation, and the
 * composer's own Send would be open. `closed` is what the surface closes its
 * composer for. */
export function canResendFailedTurn(
	session: AgentChatSettledSnapshot,
	closed = false,
): boolean {
	const failure = session.page?.latestFailure;
	if (!failure || failure.itemId === session.resentFailureItemId) return false;
	if (session.reconnecting || session.activeTurn) return false;
	if (session.queuedMessages.length > 0) return false;
	return (
		chatComposerGate({
			disabled: closed,
			draftMoving: false,
			replacing: false,
			switching: false,
			submitting: false,
			sessionReady: session.phase === "ready",
			sessionSending: session.sending,
			unconfirmedSend: session.retryTurnAvailable,
			providerExited: currentProviderExit(session) !== undefined,
			hasContent: Boolean(failure.userInput?.trim()),
		}).send.kind === "ready"
	);
}
