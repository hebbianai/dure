import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import { promptLine } from "@/lib/agents/promptLine";

/** Whether a title is a message rather than a name. A name, from a person or
 * their provider, is one line without the `dure send` header. */
function isMessage(title: string): boolean {
	return title.includes("\n") || splitDureSendHeader(title) !== null;
}

/** Provider conversations, titled as every list shows them. A conversation
 * nobody named is titled by its last message as it was sent, so that title
 * reads as the message does on an agent's row (`promptLine`). A name stays
 * exactly as it was given. */
export function withReadableTitles<T extends { readonly title: string }>(
	conversations: readonly T[],
): T[] {
	return conversations.map((conversation) => {
		const { title } = conversation;
		return isMessage(title)
			? { ...conversation, title: promptLine(title) || title }
			: conversation;
	});
}
