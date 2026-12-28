/** A right swipe opens Work. The same gesture, mirrored on the list,
 * closes it. Only the first movement outside the hold slop picks an axis.
 * After that the finger can change direction freely. */

import { HOLD_MS, HOLD_SLOP } from "./holdDrag";

/** How far right a drag goes to open the list. */
export const SWIPE_OPEN_PX = 72;
/** A rightward flick at least this fast opens it from any distance. */
const SWIPE_FLING_PX_PER_MS = 0.5;

/** What a drag that moved `dx` across and `dy` down in `ms` so far is. It
 * says which way it goes when it leaves the hold's slop, and one still in it
 * when the hold arms is the hold's. */
export function swipeIntent(dx: number, dy: number, ms: number): "undecided" | "swipe" | "other" {
	if (ms >= HOLD_MS) return "other";
	if (Math.abs(dx) <= HOLD_SLOP && Math.abs(dy) <= HOLD_SLOP) return "undecided";
	return dx > 0 && dx >= 2 * Math.abs(dy) ? "swipe" : "other";
}

/** Distance and velocity are signed toward the other screen. A flick
 * back toward the origin wins even after crossing the distance threshold. */
export function swipeSettles(distance: number, velocity: number): boolean {
	if (distance <= 0) return false;
	if (Math.abs(velocity) >= SWIPE_FLING_PX_PER_MS) return velocity > 0;
	return distance >= SWIPE_OPEN_PX;
}

/** Use only the last stretch of the drag for velocity, including time
 * resting before lift. A single move starts at the original touch. */
export function swipeOpens(dx: number, ms: number, recent = dx): boolean {
	return swipeSettles(dx, recent / Math.max(ms, 1));
}

const FLICK_MS = 80;
const CONTROLS = "input, textarea, [contenteditable], .chat__composer, .tray, .dpad, .session__views, .session__icons, .terminal__scroll-to-bottom, .incoming";
const OVERLAYS = 'dialog[open], [role="dialog"], [role="alertdialog"], [aria-modal="true"], .sheet, .image-viewer, .terminal-paste-menu';

function ownsSideways(target: EventTarget | null, surface: HTMLElement, closing: boolean): boolean {
	if (document.getSelection()?.isCollapsed === false || document.querySelector(OVERLAYS)) return true;
	for (let node = target instanceof Element ? target : null; node && node !== surface; node = node.parentElement) {
		if (node.matches(CONTROLS)) return true;
		const { overflowX } = getComputedStyle(node);
		if (overflowX !== "auto" && overflowX !== "scroll") continue;
		if (closing ? node.scrollLeft + node.clientWidth < node.scrollWidth - 1 : node.scrollLeft > 0) return true;
	}
	return false;
}

export type SwipeAction = () => void | Promise<void>;

interface SwipeMotion {
	readonly closing: boolean;
	enabled(): boolean;
	lock(): boolean;
	move(dx: number): void;
	settle(commit?: SwipeAction): void;
}

/** Bind only where Back leads to Work, or on the drawer that leads back
 * to the conversation. Navigation belongs to the completed settle. */
export function swipeOpensList<E extends HTMLElement>(
	surface: E, open: SwipeAction | undefined, motion?: SwipeMotion,
): E {
	if (!open) return surface;
	const closing = motion?.closing ?? false;
	const sign = closing ? -1 : 1;
	let start: { x: number; y: number; at: number; id: number } | undefined;
	let locked = false;
	let last = { dx: 0, at: 0 };
	let sample = last;

	function finish(commit?: SwipeAction) {
		start = undefined;
		if (!locked) return;
		locked = false;
		if (motion) motion.settle(commit);
		else commit?.();
	}

	surface.addEventListener("touchstart", (event) => {
		const touch = event.touches[0];
		if (event.touches.length !== 1 || !touch) return finish();
		// A row redrawn under the finger never says that its touch ended.
		if (start) finish();
		if (motion && !motion.enabled()) return;
		if (ownsSideways(event.target, surface, closing)) return;
		start = { x: touch.clientX, y: touch.clientY, at: event.timeStamp, id: touch.identifier };
		sample = last = { dx: 0, at: start.at };
	}, { passive: true });

	// Capture before pull-to-refresh and terminal scrolling. Neither should
	// interpret vertical drift after the horizontal gesture has locked.
	surface.addEventListener("touchmove", (event) => {
		if (!start) return;
		const touch = event.touches[0];
		if (event.touches.length !== 1 || touch.identifier !== start.id || (motion && !motion.enabled()) ||
			document.getSelection()?.isCollapsed === false)
			return finish();
		const dx = touch.clientX - start.x;
		const at = event.timeStamp;
		if (!locked) {
			const intent = swipeIntent(sign * dx, touch.clientY - start.y, at - start.at);
			if (intent === "other" || event.defaultPrevented) return finish();
			if (intent === "undecided") return;
			if (motion && !motion.lock()) return finish();
			locked = true;
		}
		if (event.cancelable) event.preventDefault();
		if (at - sample.at > FLICK_MS || (dx - last.dx) * (last.dx - sample.dx) < 0) sample = last;
		last = { dx, at };
		motion?.move(dx);
	}, { passive: false, capture: true });

	surface.addEventListener("touchend", (event) => {
		if (!start || !locked || event.touches?.length || (motion && !motion.enabled())) return finish();
		const lift = event.changedTouches?.[0];
		if (lift && lift.identifier !== start.id) return finish();
		const dx = lift ? lift.clientX - start.x : last.dx;
		const recent = event.timeStamp - last.at > FLICK_MS ? 0 : dx - sample.dx;
		finish(swipeOpens(sign * dx, event.timeStamp - sample.at, sign * recent) ? open : undefined);
	}, { passive: true });
	surface.addEventListener("touchcancel", () => finish(), { passive: true });
	return surface;
}
