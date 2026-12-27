// The versions of a message an agent sent again because its files changed
// (#4573): the newest stands in the conversation, with the earlier ones
// folded under it. One the person answered stays where it is, as their words
// are about it.
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

/** The earlier versions of a message, as they show with it. */
export interface EarlierVersions {
	/** The ones folded under it, oldest first. */
	messages: readonly TeamMessage[];
	/** Older ones may come with the messages before the first one held. */
	partial: boolean;
	/** The number of the last one that stays in its own place. */
	stays?: number;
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

/** The messages sent as versions of one, by the number of the first, each in
 * order. Told from the messages alone: that an earlier one was replaced, or
 * is the newest again, may be heard later than what made it so. */
function chainsOf(messages: readonly TeamMessage[]): ReadonlyMap<number, readonly TeamMessage[]> {
	const chains = new Map<number, TeamMessage[]>();
	for (const { replaces } of messages) if (replaces) chains.set(replaces.first, []);
	if (chains.size > 0) for (const message of messages) chains.get(message.replaces?.first ?? message.seq)?.push(message);
	return chains;
}

/** The numbers of the messages a newer version stands for. */
export function replacedMessages(messages: readonly TeamMessage[]): ReadonlySet<number> {
	return new Set([...chainsOf(messages).values()].flatMap((chain) => chain.filter(isShown).slice(0, -1).map(({ seq }) => seq)));
}

/** How the versions among `messages`, which are in order, show to `viewer`. */
export function messageVersions(messages: readonly TeamMessage[], viewer: PrincipalId): MessageVersions {
	const under = new Map<number, EarlierVersions>();
	const folded = new Set<number>();
	const newer = new Map<number, number>();
	const chains = chainsOf(messages);
	if (chains.size === 0) return { under, folded, newer };
	const own = messages.filter((message) => message.author === viewer);
	/** The person replied to it, or wrote while it was the newest version. */
	const answered = ({ seq, replies }: TeamMessage, next: number) =>
		replies > 0 || own.some((said) => said.answers?.seq === seq || (said.seq > seq && said.seq < next));
	const start = messages[0]?.seq ?? 0;
	for (const [first, chain] of chains) {
		const newest = chain.filter(isShown).pop();
		if (!newest?.replaces) continue;
		const versions: TeamMessage[] = [];
		let stays: number | undefined;
		for (const [index, message] of chain.entries()) {
			if (message.seq >= newest.seq) break;
			if (!isShown(message)) continue;
			if (answered(message, chain[index + 1].seq)) {
				newer.set(message.seq, newest.seq);
				stays = message.seq;
			} else {
				folded.add(message.seq);
				versions.push(message);
			}
		}
		under.set(newest.seq, { messages: versions, partial: first < start, ...(stays === undefined ? {} : { stays }) });
	}
	return { under, folded, newer };
}
