import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { type CloudChangesWaiting, readCloudChangesWaiting } from "@/lib/agents/chat/cloudResult";
import { canSendNow } from "@/lib/agents/chat/failedTurnResend";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";

interface CloudQuestion {
	readonly itemId: string;
	readonly waiting: CloudChangesWaiting;
}

/** Where this desktop keeps the last question that got Not now. */
const notNowKey = (session: AgentChatSettledSnapshot) =>
	JSON.stringify(["cloud-question-not-now", session.page?.binding.interactionSessionId]);

/** The changes that the conversation's newest turn left in the cloud, until
 * the person answers whether to bring them here (#4429). */
export function openCloudQuestion(session: AgentChatSettledSnapshot): CloudQuestion | undefined {
	if (session.activeTurn || session.queuedMessages.length > 0) return undefined;
	const rows = session.page?.rows ?? [];
	for (let at = rows.length - 1; at >= 0; at--) {
		const { itemId, body } = rows[at].item;
		const waiting = readCloudChangesWaiting(body);
		if (waiting)
			return itemId === session.answeredCloudQuestion ||
				itemId === readPresentationItem(browserLocalStorage(), notNowKey(session))
				? undefined
				: { itemId, waiting };
		// A later turn is about something else.
		if (
			(body.type === "lifecycle" && body.state === "turn_started") ||
			(body.type === "message" && body.role === "user")
		)
			return undefined;
	}
	return undefined;
}

/** Sends `message` for a yes to `itemId`'s question, as the composer's send
 * does; none is Not now, which this desktop remembers. The session records it
 * first, for every surface of the window, so a second press sends nothing. */
export async function answerCloudQuestion(
	session: AgentChatSessionPort,
	itemId: string,
	message?: string,
): Promise<void> {
	const snapshot = session.snapshot();
	if (openCloudQuestion(snapshot)?.itemId !== itemId) return;
	if (message && !canSendNow(snapshot, false)) return;
	session.update({ answeredCloudQuestion: itemId });
	if (!message) {
		const storage = browserLocalStorage();
		if (storage) writePresentationItem(storage, notNowKey(snapshot), itemId);
		return;
	}
	await session.send(message, (_input, error) => {
		// Nothing was sent or retained: the question stands again.
		session.update({
			answeredCloudQuestion: undefined,
			actionError: agentChatErrorMessage(error),
		});
	});
}
