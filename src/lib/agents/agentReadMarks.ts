// How far the person has read each Agent's results (#2056): "read through
// turn N", kept by the backend that hosts the Agent so the desktop and the
// phone read one fact. Looking at the Agent here raises it; the catalog
// carries it to the phone, whose Has a result leaves out a result read here.
//
// Turns are counted the way the Agent's runtime counts them: per Host
// generation, or per conversation timeline for a chat Agent, which the
// watcher reads alike (`HmuxStateInput`). A new generation counts from zero,
// so a mark names its count and says nothing about another. A mark only
// rises: a late or repeated write never unreads a turn.
//
// Turn 0 is what the Agent showed as its count began: a new Host takes over
// with the last result still on screen. A mark of 0 says that was read, and
// reading the count before through its last turn reads it too.

/** The count an Agent's runtime numbers its finished turns in now, and how
 * many it has finished there. */
export interface AgentTurns {
	readonly terminalEpoch: string;
	readonly completed: number;
}

/** One Agent's marks: how many turns of each count the person has read. */
export type AgentReadMarks = Readonly<Record<string, number>>;

/** How far the person has read the Agent's turns in its current count, as
 * the catalog carries it (`SessionPresentation.read`). `readThrough` is
 * absent while nothing in the count was read. */
export interface AgentResultRead {
	readonly terminalEpoch: string;
	readonly turns: number;
	readonly readThrough?: number;
}

/** `marks` with `readThrough` turns of `terminalEpoch` read, never fewer
 * than before. The same object when that reads no further. */
export function withReadThrough(
	marks: AgentReadMarks | undefined,
	terminalEpoch: string,
	readThrough: number,
): AgentReadMarks | undefined {
	const held = marks?.[terminalEpoch];
	if (held !== undefined && readThrough <= held) return marks;
	return { ...marks, [terminalEpoch]: readThrough };
}

/** `marks` once the Agent's runtime moved from the count `previous` to a new
 * one, `next`: its last result, read through the end of `previous`, is what
 * the new count shows before its first turn. The same object otherwise. */
export function withCarriedReadMark(
	marks: AgentReadMarks | undefined,
	previous: AgentTurns | undefined,
	next: AgentTurns,
): AgentReadMarks | undefined {
	if (
		!previous ||
		previous.terminalEpoch === next.terminalEpoch ||
		next.completed !== 0 ||
		(marks?.[previous.terminalEpoch] ?? -1) < previous.completed
	) {
		return marks;
	}
	return withReadThrough(marks, next.terminalEpoch, 0);
}

/** `marks` with every mark of `reported` that reads further. The same object
 * when none does. */
export function withReadMarks(
	marks: AgentReadMarks | undefined,
	reported: AgentReadMarks,
): AgentReadMarks | undefined {
	let next = marks;
	for (const [terminalEpoch, readThrough] of Object.entries(reported)) {
		next = withReadThrough(next, terminalEpoch, readThrough);
	}
	return next;
}

/** The marks of `local` that read further than `confirmed`: what this
 * client has not told the backend yet. */
export function unconfirmedReadMarks(
	local: AgentReadMarks | undefined,
	confirmed: AgentReadMarks | undefined,
): [terminalEpoch: string, readThrough: number][] {
	return Object.entries(local ?? {}).filter(
		([terminalEpoch, readThrough]) =>
			readThrough > (confirmed?.[terminalEpoch] ?? -1),
	);
}

/** What the catalog says of an Agent whose turns and marks are known. */
export function agentResultRead(
	turns: AgentTurns,
	marks: AgentReadMarks | undefined,
): AgentResultRead {
	const readThrough = marks?.[turns.terminalEpoch];
	return {
		terminalEpoch: turns.terminalEpoch,
		turns: turns.completed,
		...(readThrough === undefined ? {} : { readThrough }),
	};
}

/** Whether the Agent has a result nobody has read: its newest finished turn
 * is past its count's mark, by its backend or this window. A count nobody
 * has marked counts only once this window watched one of its turns finish
 * (`watchedCount`), so the results agents finished before anyone kept marks
 * never read as unread. */
export function resultUnread(
	turns: AgentTurns | undefined,
	marks: AgentReadMarks | undefined,
	watchedCount: string | undefined,
): boolean {
	if (!turns) return false;
	const readThrough = marks?.[turns.terminalEpoch];
	if (readThrough !== undefined) return readThrough < turns.completed;
	return watchedCount === turns.terminalEpoch && turns.completed > 0;
}

/** Whether the person has read the Agent's newest result, by the shared
 * mark. Undefined when the mark says nothing: none was carried, or nothing
 * was read in a count with no finished turn, whose result predates it. */
export function resultRead(
	read: AgentResultRead | undefined,
): boolean | undefined {
	if (!read) return undefined;
	if (read.readThrough !== undefined) return read.readThrough >= read.turns;
	return read.turns === 0 ? undefined : false;
}
