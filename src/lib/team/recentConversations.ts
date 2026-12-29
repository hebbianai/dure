// The list of what agents say to the person (#2651, #2824): one row per
// conversation, of every computer that keeps some. What waits for the person
// is on top, then the newest message first.
// The phone's Home draws it. What waits for the person is the same on the Work
// screen, whose list also holds the app's agents (`conversationList.ts`).
//
// A computer that can't be reached keeps the rows it last gave, with when
// that was, so the person sees how old they are.
import type { TeamParty, TeamRecentConversation } from "@/lib/team/teamModel";

/** What one computer last said. */
export interface RecentSource {
	/** Names the computer among those asked. */
	id: string;
	label: string;
	/** False once it couldn't be reached: the rows are as old as `readAtMs`.
	 * One that wasn't asked yet isn't called unreachable. */
	reachable: boolean;
	/** When the rows were read. */
	readAtMs: number;
	rows: readonly TeamRecentConversation[];
}

export interface RecentListRow {
	/** [`recentKey`]. */
	key: string;
	source: RecentSource;
	row: TeamRecentConversation;
}

/** Names a conversation among all computers. */
export const recentKey = (source: string, conversation: string) => JSON.stringify([source, conversation]);

/** Every computer's rows as one list. */
export function recentList(sources: readonly RecentSource[]): readonly RecentListRow[] {
	return sources
		.flatMap((source) =>
			source.rows.map((row) => ({ key: recentKey(source.id, row.conversation), source, row })),
		)
		.sort(
			(a, b) =>
				Number(waitsForPerson(b.row)) - Number(waitsForPerson(a.row)) ||
				b.row.newest.atMs - a.row.newest.atMs ||
				(a.key < b.key ? -1 : 1),
		);
}

/** Something in the conversation is unread, or a question in it has no answer
 * yet. Reading a question doesn't answer it. */
export function waitsForPerson(row: TeamRecentConversation): boolean {
	return row.unread > 0 || (row.asking ?? 0) > 0;
}

/** The computers whose rows are old, for the list to say so once each. */
export function staleSources(sources: readonly RecentSource[]): readonly RecentSource[] {
	return sources.filter((source) => !source.reachable && source.rows.length > 0);
}

/** The agent a direct conversation is with. */
export function recentAgent(row: TeamRecentConversation): TeamParty | undefined {
	return row.with.find((party) => party.kind === "agent");
}

/** The agent a live direct conversation is with: absent for non-DMs or an
 * agent its backend reports as gone (`here === false`). */
export function liveDirectAgentId(
	row: Pick<TeamRecentConversation, "kind" | "with">,
): string | undefined {
	if (row.kind !== "dm") return undefined;
	const party = row.with.find((member) => member.kind === "agent");
	return party?.agentId && party.here !== false ? party.agentId : undefined;
}

/** The newest words are the reader's own. The list names everyone in a
 * conversation but its reader (`with`), so they are the words none of those
 * wrote. Without its agent named, none are taken for the reader's. */
export function newestIsReaders(row: TeamRecentConversation): boolean {
	return recentAgent(row) !== undefined && !row.with.some((party) => party.principal === row.newest.author);
}

/** The reader spoke last and has no answer yet. A queue withdrawal ends that
 * without changing who wrote the preview. Older backends only report
 * authorship. */
export function readerMessageUnanswered(row: TeamRecentConversation): boolean {
	return newestIsReaders(row) && !row.messagesWithdrawn;
}

/** The agent hasn't received what the reader wrote last. An older backend
 * doesn't say when it has: the message then waits until it is answered. */
export function readerMessageWaits(row: TeamRecentConversation): boolean {
	return readerMessageUnanswered(row) && !row.messagesReceived;
}

/** Nobody knows whether the agent has something the reader wrote since it
 * last wrote (#4301). Dure gives no such message again by itself, so its
 * row says so until the agent writes, and waits for the reader while the
 * agent could take it (`unconfirmedWaits`). An agent that was removed writes
 * nothing any more: its row says and waits for nothing. */
export function readerMessageUnconfirmed(row: TeamRecentConversation): boolean {
	return row.messagesUnconfirmed === true && recentAgent(row)?.here !== false;
}

/** A fast server's message time is capped at each read. Keep the first cap
 * while it moves, then converge on the actual time once it is a minute past. */
export function firstMessageTime(
	previous: readonly TeamRecentConversation[],
	row: TeamRecentConversation,
	nowMs = Date.now(),
): TeamRecentConversation {
	if (nowMs - row.newest.atMs > 60_000) return row;
	const before = previous.find((each) => each.conversation === row.conversation)?.newest;
	if (before?.seq !== row.newest.seq || before.atMs >= row.newest.atMs) return row;
	return { ...row, newest: { ...row.newest, atMs: before.atMs } };
}
