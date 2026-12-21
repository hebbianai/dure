// Where the "New" line stands in an open conversation (#2970). The person
// sees a conversation as the app's alerts take it (chatViews.ts): the window
// has their focus, its page shows and the conversation's newest message is
// on screen. What comes while they see it is read as it comes, with no line
// over it. What came while they were away (the window hidden or behind
// another app, or the timeline scrolled up) has the line over it until they
// have been at the end for a moment.
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

/** How long the person is at a conversation's end before the line over what
 * came while they were away goes. */
export const LINE_STAYS_MS = 3_000;

export interface ReadingLine {
	/** The line stands over the first message after this one. */
	after: number;
	/** The newest message while the person last saw the end; none while they
	 * don't see it. */
	seen?: number;
}

/** The line of a conversation opened with `lastReadSeq` read. */
export function openedLine(lastReadSeq: number): ReadingLine {
	return { after: lastReadSeq };
}

/** The newest of `messages` that `viewer` wrote, else 0. */
export function newestOwn(messages: readonly TeamMessage[], viewer: PrincipalId): number {
	let seq = 0;
	for (const message of messages) if (message.author === viewer && message.seq > seq) seq = message.seq;
	return seq;
}

/** The line now that the conversation's newest message is `lastSeq`, the
 * newest the person wrote is `own`, and they see its end or not. The same
 * line when nothing moved it. */
export function lineNow(line: ReadingLine, lastSeq: number, own: number, seen: boolean): ReadingLine {
	// What the person wrote they read first.
	let after = Math.max(line.after, own);
	if (!seen) return after === line.after && line.seen === undefined ? line : { after };
	// Nothing new showed while they were at the end: what comes is read as it comes.
	if (line.seen !== undefined && after >= line.seen) after = Math.max(after, lastSeq);
	return after === line.after && line.seen === lastSeq ? line : { after, seen: lastSeq };
}

/** The line stands over what came while the person was away, and they see
 * the end: it goes once they have been there for `LINE_STAYS_MS`. */
export function lineGoes(line: ReadingLine): boolean {
	return line.seen !== undefined && line.after < line.seen;
}

/** The line once the person has been at the end for a moment: past all they
 * saw there. */
export function lineGone(line: ReadingLine): ReadingLine {
	return line.seen !== undefined && lineGoes(line) ? { after: line.seen, seen: line.seen } : line;
}
