/**
 * Whether a scrolled list follows its end, so that what arrives at the end
 * stays in view.
 *
 * The person's scrolling decides: a scroll that lands at the end starts
 * following and one that leaves it stops. Layout never decides. Rows that
 * replace others, or measure unlike their estimate, can leave the geometry
 * short of the end for a moment, and a scroll report read against that
 * geometry is no evidence that the person moved away. So:
 *
 * - A report that repeats the last offset decides nothing. WebKit repeats a
 *   report after a layout, against content that may have grown below it
 *   since.
 * - The report of the list's own write can start following but never stop
 *   it: it arrives a frame after the write, by which time rows may have
 *   arrived below the written end. Only the next report can be that echo; a
 *   later scroll to the same offset is the person's.
 *
 * Offsets are native scroll positions.
 */
export function createScrollEndFollow() {
	// A list opens at its end.
	let following = true;
	let reported: number | undefined;
	let echo: number | undefined;
	return {
		get following() {
			return following;
		},
		/** The list moved its native offset itself. A write that did not move
		 * it is never reported. */
		wrote(from: number, to: number) {
			if (to !== from) echo = to;
		},
		/** Returns true when the reader moved, excluding repeats and our writes. */
		scrolled(offset: number, atEnd: boolean): boolean {
			const own = offset === echo;
			echo = undefined;
			if (offset === reported) return false;
			reported = offset;
			if (atEnd) following = true;
			else if (!own) following = false;
			return !own;
		},
		/** An explicit jump to the end. */
		follow() {
			following = true;
		},
		/** An explicit jump away from the end, to a row the person asked for:
		 * the report of that write alone would keep following. */
		unfollow() {
			following = false;
		},
	};
}

export type ScrollEndFollow = ReturnType<typeof createScrollEndFollow>;
