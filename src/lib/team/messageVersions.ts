// The versions of a message an agent sent again because its files changed
// (#4573): the newest stands in the conversation, with the earlier ones
// folded under it. One the person answered stays where it is, as their words
// are about it.
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

/** The earlier versions folded under a message, oldest first. */
export interface EarlierVersions {
	messages: readonly TeamMessage[];
	/** Older ones may come with the messages before the first one held. */
	partial: boolean;
}

export interface MessageVersions {
	/** By the number of the newest version. */
	under: ReadonlyMap<number, EarlierVersions>;
	/** The messages that show under another. */
	folded: ReadonlySet<number>;
	/** An earlier version that stays, by its number: the newest one's. */
	newer: ReadonlyMap<number, number>;
}

const isShown = (message: TeamMessage) => message.deletedAtMs === undefined && message.shownAs !== "removed";
/** What every version of one message has in common. */
const chainOf = (message: TeamMessage) => message.replaces?.first ?? message.seq;

/** How the versions among `messages`, which are in order, show to `viewer`. */
export function messageVersions(messages: readonly TeamMessage[], viewer: PrincipalId): MessageVersions {
	const newest = new Map<number, TeamMessage>();
	for (const message of messages)
		if (message.replaces && message.replacedBy === undefined && isShown(message)) newest.set(chainOf(message), message);
	const under = new Map<number, EarlierVersions>();
	const folded = new Set<number>();
	const newer = new Map<number, number>();
	if (newest.size === 0) return { under, folded, newer };
	const own = messages.filter((message) => message.author === viewer);
	/** The person replied to it, or wrote while it was the newest version. */
	const answered = ({ seq, replacedBy = seq, replies }: TeamMessage) =>
		replies > 0 || own.some((said) => said.answers?.seq === seq || (said.seq > seq && said.seq < replacedBy));
	const earlier = new Map<number, TeamMessage[]>();
	for (const message of messages) {
		const now = newest.get(chainOf(message));
		if (!now || message.replacedBy === undefined || !isShown(message)) continue;
		if (answered(message)) {
			newer.set(message.seq, now.seq);
			continue;
		}
		folded.add(message.seq);
		const versions = earlier.get(now.seq);
		if (versions) versions.push(message);
		else earlier.set(now.seq, [message]);
	}
	const start = messages[0]?.seq ?? 0;
	for (const [first, { seq }] of newest) {
		const partial = first < start;
		const versions = earlier.get(seq) ?? [];
		if (partial || versions.length > 0) under.set(seq, { messages: versions, partial });
	}
	return { under, folded, newer };
}
