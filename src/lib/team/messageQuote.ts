// What a reply shows of the message it answers, in one line: above the
// reply's words in the conversation, and in the box while it is written.
import { messagePreview } from "@/lib/team/messageContent";
import { isSecretAsk, type PrincipalId, type TeamMessage } from "@/lib/team/teamModel";

/** The answered message as a quote shows it. `earlier`: it is not among the
 * messages read here, so nothing is said of it but that. */
export type MessageQuote =
	| { is: "words"; seq: number; author: PrincipalId; words: string }
	| { is: "deleted" | "removed" | "earlier" };

/** The quote of message `seq` among `messages`, the ones the conversation
 * has read. Its first line with words; for files alone, their names. */
export function messageQuote(messages: readonly TeamMessage[] | undefined, seq: number): MessageQuote {
	const answered = messages?.find((each) => each.seq === seq);
	if (!answered) return { is: "earlier" };
	if (answered.shownAs === "removed") return { is: "removed" };
	if (answered.deletedAtMs !== undefined) return { is: "deleted" };
	const words = messagePreview(answered.body) || (answered.attachments ?? []).map((file) => file.name).join(", ");
	return { is: "words", seq, author: answered.author, words };
}

/** The newest message that can be replied to: what Up in an empty box picks. */
export function newestToAnswer(messages: readonly TeamMessage[] | undefined): number | undefined {
	const there = (messages ?? []).filter(
		(each) =>
			each.deletedAtMs === undefined &&
			each.shownAs !== "removed" &&
			each.threadRoot === undefined &&
			!isSecretAsk(each),
	);
	return there[there.length - 1]?.seq;
}
