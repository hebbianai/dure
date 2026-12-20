// The list of what agents say to the person (#2651, #2824): one row per
// conversation, of every computer that keeps some. What waits for the person
// is on top, then the newest message first.
// The desktop's Work screen and the phone draw it from here.
//
// A computer that can't be reached keeps the rows it last gave, with when
// that was, so the person sees how old they are.
import type { TeamRecentParty, TeamRecentRow } from "@/lib/team/client/recentAnswer";

/** The most rows kept of one computer: its newest. */
export const KEPT_ROWS = 50;

/** What one computer last said. */
export interface RecentSource {
	/** Names the computer among those asked. */
	id: string;
	label: string;
	/** The last read went through. */
	reachable: boolean;
	/** When the rows were read. */
	readAtMs: number;
	rows: readonly TeamRecentRow[];
}

export interface RecentListRow {
	/** Names the conversation among all computers. */
	key: string;
	source: RecentSource;
	row: TeamRecentRow;
}

/** Every computer's rows as one list. */
export function recentList(sources: readonly RecentSource[]): readonly RecentListRow[] {
	return sources
		.flatMap((source) =>
			source.rows.map((row) => ({ key: JSON.stringify([source.id, row.conversation]), source, row })),
		)
		.sort(
			(a, b) =>
				Number(waitsForPerson(b.row)) - Number(waitsForPerson(a.row)) ||
				b.row.newest.atMs - a.row.newest.atMs ||
				(a.key < b.key ? -1 : 1),
		);
}

/** How many conversations wait for the person: something in them is unread, or
 * a question in them has no answer yet. Reading a question doesn't answer it. */
export function recentWaiting(sources: readonly RecentSource[]): number {
	return sources.reduce((sum, source) => sum + source.rows.filter(waitsForPerson).length, 0);
}

function waitsForPerson(row: TeamRecentRow): boolean {
	return row.unread > 0 || row.asking > 0;
}

/** The computers whose rows are old, for the list to say so once each. */
export function staleSources(sources: readonly RecentSource[]): readonly RecentSource[] {
	return sources.filter((source) => !source.reachable && source.rows.length > 0);
}

/** What is kept of `source` for when it can't be reached. */
export function keptSource(source: RecentSource): RecentSource {
	return { ...source, rows: source.rows.slice(0, KEPT_ROWS) };
}

/** The agent a direct conversation is with. */
export function recentAgent(row: TeamRecentRow): TeamRecentParty | undefined {
	return row.with.find((party) => party.kind === "agent");
}
