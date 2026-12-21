/**
 * A swipe right anywhere on a conversation opens the Work list (#3089), as
 * the chat apps people know do: the list's button is at the top, out of the
 * thumb's reach.
 *
 * The page scrolls up and down under the same finger, so a drag opens the
 * list only once it is clearly sideways and to the right (`swipeIntent`), and
 * only when it goes far enough or is flicked (`swipeOpens`). A drag that
 * starts where something else moves sideways is left to it: a field, text
 * being selected, or a block that scrolls across and is not at its start.
 */

/** How far a finger travels before the drag says which way it goes. */
export const SWIPE_INTENT_PX = 10;
/** How far right a drag goes to open the list. */
export const SWIPE_OPEN_PX = 72;
/** A rightward flick at least this fast opens it from any distance. */
export const SWIPE_FLING_PX_PER_MS = 0.5;

/** What a drag that moved `dx` across and `dy` down so far is. */
export function swipeIntent(dx: number, dy: number): "undecided" | "swipe" | "other" {
	if (Math.hypot(dx, dy) < SWIPE_INTENT_PX) return "undecided";
	return dx > 0 && dx >= 2 * Math.abs(dy) ? "swipe" : "other";
}

/** Whether a sideways drag that went `dx` right in `ms` opens the list. */
export function swipeOpens(dx: number, ms: number): boolean {
	return dx >= SWIPE_OPEN_PX || (dx > 0 && dx / Math.max(ms, 1) >= SWIPE_FLING_PX_PER_MS);
}

/** Whether a touch on `target` belongs to something under it that moves sideways itself. */
function ownsSideways(target: EventTarget | null, surface: HTMLElement): boolean {
	if (document.getSelection()?.isCollapsed === false) return true;
	for (let node = target instanceof Element ? target : null; node && node !== surface; node = node.parentElement) {
		if (node.matches("input, textarea, [contenteditable]")) return true;
		const { overflowX } = getComputedStyle(node);
		if ((overflowX === "auto" || overflowX === "scroll") && node.scrollLeft > 0) return true;
	}
	return false;
}

/** Opens the list with `open` on a swipe right over `surface`; with no
 * `open`, as where the back leads elsewhere, `surface` is left as it is. */
export function swipeOpensList<E extends HTMLElement>(surface: E, open: (() => void) | undefined): E {
	if (!open) return surface;
	let start: { readonly x: number; readonly y: number; readonly at: number } | undefined;
	let intent: ReturnType<typeof swipeIntent> = "undecided";
	surface.addEventListener(
		"touchstart",
		(event) => {
			const touch = event.touches[0];
			const one = event.touches.length === 1 && touch && !ownsSideways(event.target, surface);
			start = one ? { x: touch.clientX, y: touch.clientY, at: event.timeStamp } : undefined;
			intent = "undecided";
		},
		{ passive: true },
	);
	surface.addEventListener(
		"touchmove",
		(event) => {
			const touch = event.touches[0];
			if (start && touch && intent === "undecided") intent = swipeIntent(touch.clientX - start.x, touch.clientY - start.y);
		},
		{ passive: true },
	);
	surface.addEventListener(
		"touchend",
		(event) => {
			const touch = event.changedTouches[0];
			if (start && touch && intent === "swipe" && swipeOpens(touch.clientX - start.x, event.timeStamp - start.at)) open();
			start = undefined;
		},
		{ passive: true },
	);
	surface.addEventListener("touchcancel", () => (start = undefined), { passive: true });
	return surface;
}
