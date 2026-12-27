import { cutNoticeMessages } from "@/lib/agents/attachmentPrompt";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";

/** The message a failed turn held, as its person sent it: their own words,
 * where Dure had given them to the agent inside its notice of a cut turn.
 * Undefined where that notice gave more than one message: they were sent
 * apart, each with what Dure wrote around it, and are not sent again as
 * one. */
function failedMessage(userInput: string | null | undefined): string | undefined {
	if (!userInput) return undefined;
	const messages = cutNoticeMessages(userInput);
	return messages.length === 1 ? messages[0] : undefined;
}

/** Whether a message with `hasContent` could be sent now, as the composer's own
 * Send would be. `held` is what the caller alone knows holds it back. */
export function canSendNow(
	session: AgentChatSettledSnapshot,
	held: boolean,
	hasContent = true,
): boolean {
	return (
		!session.reconnecting &&
		chatComposerGate({
			disabled: held,
			draftMoving: false,
			replacing: false,
			switching: false,
			submitting: false,
			sessionReady: session.phase === "ready",
			sessionSending: session.sending,
			unconfirmedSend: session.retryTurnAvailable,
			hasContent,
		}).send.kind === "ready"
	);
}

/** Whether the session can send its latest failed turn's message again, at
 * the person's press: the store kept that message, this failure's was not
 * sent again yet, nothing runs or waits in the conversation, and the
 * composer's own Send would be open. `held` is what the caller alone knows
 * holds it back: the surface closes its composer, or the failed turn left an
 * answer it was still writing (`liveText`). */
export function canResendFailedTurn(
	session: AgentChatSettledSnapshot,
	held = false,
): boolean {
	const failure = session.page?.latestFailure;
	if (!failure || failure.itemId === session.resentFailureItemId) return false;
	if (session.activeTurn || session.queuedMessages.length > 0) return false;
	return canSendNow(session, held, Boolean(failedMessage(failure.userInput)?.trim()));
}

/** Sends the latest failed turn's message again as the composer's send does
 * (`failedMessage`). The session records it before it sends, for every
 * surface of the window that shows the failure, so a second press sends
 * nothing. */
export async function resendFailedTurn(
	session: AgentChatSessionPort,
): Promise<void> {
	const snapshot = session.snapshot();
	const { page } = snapshot;
	const failure = page?.latestFailure;
	const message = failedMessage(failure?.userInput);
	if (!page || !failure || !message) return;
	if (!canResendFailedTurn(snapshot, page.liveText.length > 0)) return;
	session.update({ resentFailureItemId: failure.itemId });
	await session.send(message, (_input, error) => {
		// Nothing was sent or retained: the failure offers it again.
		session.update({
			resentFailureItemId: undefined,
			actionError: agentChatErrorMessage(error),
		});
	});
}
