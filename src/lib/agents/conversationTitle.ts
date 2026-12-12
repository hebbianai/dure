import { promptLine } from "@/lib/agents/promptLine";

/** Provider conversations, titled as every list shows them. A conversation
 * nobody named is titled by its last message, so that title reads as the
 * message does on an agent's row (`promptLine`): without the header `dure
 * send` put ahead of it. */
export function withReadableTitles<T extends { readonly title: string }>(
	conversations: readonly T[],
): T[] {
	return conversations.map((conversation) => ({
		...conversation,
		title: promptLine(conversation.title) || conversation.title,
	}));
}
