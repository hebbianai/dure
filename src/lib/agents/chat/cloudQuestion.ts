import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { type CloudChangesWaiting, readCloudChangesWaiting } from "@/lib/agents/chat/cloudResult";

interface CloudQuestion {
	readonly itemId: string;
	readonly waiting: CloudChangesWaiting;
}

/** The changes that the conversation's newest turn left in the cloud, until
 * the person answers whether to bring them here (#4429). */
export function openCloudQuestion(session: AgentChatSettledSnapshot): CloudQuestion | undefined {
	if (session.activeTurn || session.queuedMessages.length > 0) return undefined;
	const rows = session.page?.rows ?? [];
	for (let at = rows.length - 1; at >= 0; at--) {
		const { itemId, body } = rows[at].item;
		const waiting = readCloudChangesWaiting(body);
		if (waiting)
			return itemId === session.answeredCloudQuestion ? undefined : { itemId, waiting };
		// A later turn is about something else.
		if (
			(body.type === "lifecycle" && body.state === "turn_started") ||
			(body.type === "message" && body.role === "user")
		)
			return undefined;
	}
	return undefined;
}

/** Whether a yes could be sent now, as the composer's own Send would be. */
export function canAnswerCloudQuestion(session: AgentChatSettledSnapshot, held = false): boolean {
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
			hasContent: true,
		}).send.kind === "ready"
	);
}

/** Sends `message` for a yes, as the composer's send does; none is Not now.
 * The session records it first, for every surface of the window, so a second
 * press sends nothing. */
export async function answerCloudQuestion(
	session: AgentChatSessionPort,
	message?: string,
): Promise<void> {
	const snapshot = session.snapshot();
	const question = openCloudQuestion(snapshot);
	if (!question || (message && !canAnswerCloudQuestion(snapshot))) return;
	session.update({ answeredCloudQuestion: question.itemId });
	if (!message) return;
	await session.send(message, (_input, error) => {
		// Nothing was sent or retained: the question stands again.
		session.update({
			answeredCloudQuestion: undefined,
			actionError: agentChatErrorMessage(error),
		});
	});
}
