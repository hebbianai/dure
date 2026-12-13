import { splitDureNotice } from "@/lib/agents/dureNotice";
import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import { promptLine, promptWords } from "@/lib/agents/promptLine";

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

/** A conversation with the last turns a list shows below its title. */
export interface ShownConversation {
	readonly title: string;
	readonly recentTurns?: readonly {
		readonly role: "user" | "agent";
		readonly text: string;
	}[];
}

/** Provider conversations with the turns shown below their titles in the
 * words someone wrote: a message without its `dure send` header and the files
 * attached to it, its lines kept for the turn that is opened. One that says
 * nothing to a person, such as a task notification, is no turn, and neither
 * is Dure's notice, which nobody typed. */
export function withReadableTurns<T extends Pick<ShownConversation, "recentTurns">>(
	conversations: readonly T[],
): T[] {
	return conversations.map((conversation) =>
		conversation.recentTurns
			? {
					...conversation,
					recentTurns: conversation.recentTurns.flatMap((turn) => {
						if (turn.role !== "user") return [turn];
						return promptLine(turn.text) && !splitDureNotice(turn.text)
							? [{ ...turn, text: promptWords(turn.text) }]
							: [];
					}),
				}
			: conversation,
	);
}
