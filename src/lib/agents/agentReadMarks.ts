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

/** The count an Agent's runtime numbers its finished turns in now, and how
 * many it has finished there. */
export interface AgentTurns {
	readonly terminalEpoch: string;
	readonly completed: number;
}

/** One Agent's marks: how many turns of each count the person has read. */
export type AgentReadMarks = Readonly<Record<string, number>>;

/** How far the person has read the Agent's turns in its current count, as
 * the catalog carries it (`SessionPresentation.read`). */
export interface AgentResultRead {
	readonly terminalEpoch: string;
	readonly turns: number;
	readonly readThrough: number;
}

/** `marks` with `readThrough` turns of `terminalEpoch` read, never fewer
 * than before. The same object when that reads no further. */
export function withReadThrough(
	marks: AgentReadMarks | undefined,
	terminalEpoch: string,
	readThrough: number,
): AgentReadMarks | undefined {
	if (readThrough <= (marks?.[terminalEpoch] ?? 0)) return marks;
	return { ...marks, [terminalEpoch]: readThrough };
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
			readThrough > (confirmed?.[terminalEpoch] ?? 0),
	);
}

/** What the catalog says of an Agent whose turns and marks are known. */
export function agentResultRead(
	turns: AgentTurns,
	marks: AgentReadMarks | undefined,
): AgentResultRead {
	return {
		terminalEpoch: turns.terminalEpoch,
		turns: turns.completed,
		readThrough: marks?.[turns.terminalEpoch] ?? 0,
	};
}

/** Whether the person has read the Agent's newest result, by the shared
 * mark. Undefined when the mark says nothing: none was carried, or the
 * Agent finished no turn in its count, so a result it shows predates it. */
export function resultRead(
	read: AgentResultRead | undefined,
): boolean | undefined {
	if (!read || read.turns === 0) return undefined;
	return read.readThrough >= read.turns;
}
