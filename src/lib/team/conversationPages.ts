// One conversation's messages as far as they were read, kept as one unbroken
// run: the newest page read again and again, and older pages before it.
import type { TeamMessagePage } from "@/lib/team/client/contract";

/** Oldest first. `more`: older ones lie before the first. */
export type ConversationPages = Pick<TeamMessagePage, "messages" | "more">;

/** The newest page, read again. What was read before it stays while the two
 * still meet; with a gap between them, only the page does. */
export function withLatest(kept: ConversationPages | undefined, page: ConversationPages): ConversationPages {
	const first = page.messages[0]?.seq;
	const last = kept?.messages[kept.messages.length - 1]?.seq;
	if (!kept || !page.more || first === undefined || last === undefined || last < first) return page;
	const older = kept.messages.filter((message) => message.seq < first);
	return older.length ? { messages: [...older, ...page.messages], more: kept.more } : page;
}

/** The page before the oldest message read. */
export function withOlder(kept: ConversationPages, page: ConversationPages): ConversationPages {
	const first = kept.messages[0]?.seq ?? Number.POSITIVE_INFINITY;
	return {
		messages: [...page.messages.filter((message) => message.seq < first), ...kept.messages],
		more: page.more,
	};
}
