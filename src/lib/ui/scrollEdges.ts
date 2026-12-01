// Which ends of a scroller hide content, so each end can say so: a list cut
// short by its cap fades where it continues instead of reading as complete.
// Pure: the caller reads the scroller and applies the result. The module
// imports no React.

/** A rounding pixel: browsers round a scroller's heights to whole pixels,
 * so content this close to the window's end is in view. */
const ROUNDING = 1;

/** Where a scroller is scrolled to, how tall its window is and how tall its
 * content is; an element has all three. */
interface ScrollWindow {
	readonly scrollTop: number;
	readonly clientHeight: number;
	readonly scrollHeight: number;
}

/** Whether content lies out of view above a scroller's window (it has been
 * scrolled) and below it (more follows). Neither for content that fits. */
export interface ScrollEdges {
	readonly above: boolean;
	readonly below: boolean;
}

/** The ends of a scroller's window past which its content is hidden. */
export function scrollEdges({
	scrollTop,
	clientHeight,
	scrollHeight,
}: ScrollWindow): ScrollEdges {
	return {
		above: scrollTop > ROUNDING,
		below: scrollHeight - (scrollTop + clientHeight) > ROUNDING,
	};
}
