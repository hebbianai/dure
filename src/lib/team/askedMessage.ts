// Where the message a person asked to see is, for its conversation's
// timeline (#2651): a click on what names a message always does something.
import type { TimelineRow } from "@/lib/team/timelineRows";

/** - `here`: among the rows, to be shown.
 * - `earlier`: before the first message held, and the host has more to give.
 * - `gone`: the conversation holds it no longer.
 * - `unread`: no message is held yet, so nothing can be said of it. */
export type AskedMessagePlace = "here" | "earlier" | "gone" | "unread";

/** Where the message `seq` is for the timeline of `rows`, which are in
 * order; `earlier` says the host has messages before the first one held. */
export function askedMessagePlace(rows: readonly TimelineRow[], seq: number, earlier: boolean): AskedMessagePlace {
	const first = rows.find((row) => row.kind === "message")?.message.seq;
	if (first === undefined) return "unread";
	if (rows.some((row) => row.kind === "message" && row.message.seq === seq)) return "here";
	return earlier && seq < first ? "earlier" : "gone";
}
