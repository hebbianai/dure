// Where a notice may sit: never over a composer. Every composer on screen
// claims its place while it is mounted, and every notice at the bottom of a
// pane or of the window is raised above the places it would cover.

import { autoUpdate } from "@floating-ui/dom";
import { createValueStore } from "@/lib/state/broadcast";

/** Between a raised notice and the composer below it. */
const GAP_PX = 8;

interface Box {
	left: number;
	right: number;
	top: number;
	bottom: number;
}

/** The last row must reach the top of the raised card, even when there
 * is a gap between the card and the bottom of the viewport. */
export function cornerClearance(viewport: Box, corner: Box): number {
	if (
		Math.min(viewport.right, corner.right) <= Math.max(viewport.left, corner.left) ||
		Math.min(viewport.bottom, corner.bottom) <= Math.max(viewport.top, corner.top)
	) return 0;
	return viewport.bottom - Math.max(viewport.top, corner.top);
}

interface Viewport {
	element: HTMLElement;
	update(corner: Box | null): void;
}

const places = createValueStore<readonly HTMLElement[]>([]);
const viewports = createValueStore<readonly Viewport[]>([]);

/** Only a mounted corner follows these viewports. Scrolling their contents
 * doesn't move them, and only a change in clearance reaches React. */
export function followCorner(element: HTMLElement, changed: (pixels: number) => void) {
	let previous = 0;
	const viewport: Viewport = {
		element,
		update(corner) {
			const next = corner ? cornerClearance(element.getBoundingClientRect(), corner) : 0;
			if (next === previous) return;
			previous = next;
			changed(next);
		},
	};
	viewports.set([...viewports.get(), viewport]);
	return () => viewports.set(viewports.get().filter((other) => other !== viewport));
}

/** Keeps notices off `place` until released: a composer with all it shows, or
 * what stands in its place. */
export function claimComposerPlace(place: HTMLElement): () => void {
	places.set([...places.get(), place]);
	return () => places.set(places.get().filter((claimed) => claimed !== place));
}

/** How far `notice` has to go up to cover none of `taken`. Above one it may
 * meet another, such as the composer of the pane on top. */
function clearLift(notice: Box, taken: readonly Box[]): number {
	let lift = 0;
	for (;;) {
		const covered = taken.find(
			(box) =>
				box.left < notice.right &&
				box.right > notice.left &&
				box.top < notice.bottom - lift &&
				box.bottom > notice.top - lift,
		);
		if (!covered) return lift;
		lift = notice.bottom - covered.top + GAP_PX;
	}
}

/** How far a notice at the bottom goes up. It clears the whole of each
 * composer, or only the box with its controls where a small pane has no room
 * above the rest. Where even that does not fit it stops at `ceiling`: a
 * notice cut off at the top could not be read or closed. */
export function noticeLift(
	notice: Box,
	ceiling: number,
	composers: readonly { place: Box; controls: Box }[],
): number {
	const room = Math.max(0, notice.top - ceiling);
	const lift = clearLift(notice, composers.map(({ place }) => place));
	if (lift <= room) return lift;
	return Math.min(room, clearLift(notice, composers.map(({ controls }) => controls)));
}

function takesRoom(element: HTMLElement): boolean {
	const { width, height } = element.getBoundingClientRect();
	return width > 0 && height > 0;
}

/** `autoUpdate`, which tells of no move of a place that took no room when it
 * began, as in a background tab: it begins again once the place shows. */
function followPlace(place: HTMLElement, notice: HTMLElement, moved: () => void): () => void {
	let shown = takesRoom(place);
	let stop = () => {};
	const start = () => {
		stop = autoUpdate(place, notice, () => {
			const wasShown = shown;
			shown = takesRoom(place);
			if (!shown || wasShown) return moved();
			stop();
			start();
		});
	};
	start();
	return () => stop();
}

function shownComposers(composers: readonly HTMLElement[]) {
	return composers.flatMap((element) => {
		// Not displayed, or a drawing of a composer that takes no input.
		if (!takesRoom(element) || element.closest("[inert]")) return [];
		const place = element.getBoundingClientRect();
		const box = element.querySelector('[data-slot="chat-composer"]');
		return [{ place, controls: box?.getBoundingClientRect() ?? place }];
	});
}

/** A brief report clears the composers without moving the messages. */
export function clearOfComposers(notice: HTMLElement | null) {
	return positionNotice(notice, false);
}

/** The corner also tells each scroll area where it landed. */
export function placeCornerNotice(notice: HTMLElement | null) {
	return positionNotice(notice, true);
}

function positionNotice(notice: HTMLElement | null, corner: boolean) {
	if (!notice) return;
	let lift = 0;
	let composers: HTMLElement[] = [];
	let readers: Viewport[] = [];
	const place = () => {
		const rect = notice.getBoundingClientRect();
		// A column is as wide as its pane; what it shows is not.
		const shown = corner ? [rect] : Array.from(notice.children, (child) => child.getBoundingClientRect());
		const base = {
			left: Math.min(...shown.map((box) => box.left)),
			right: Math.max(...shown.map((box) => box.right)),
			top: rect.top + lift,
			bottom: rect.bottom + lift,
		};
		const next = noticeLift(
			base,
			notice.offsetParent?.getBoundingClientRect().top ?? 0,
			shownComposers(composers),
		);
		if (lift !== next) {
			lift = next;
			notice.style.marginBottom = `${lift}px`;
		}
		// The card or the viewport can change size without changing the lift.
		const box = { ...base, top: base.top - lift, bottom: base.bottom - lift };
		for (const reader of readers) reader.update(box);
	};
	let following: (() => void)[] = [];
	const unfollow = () => {
		for (const stop of following) stop();
	};
	const follow = () => {
		unfollow();
		const here = (element: HTMLElement) => element.ownerDocument === notice.ownerDocument;
		composers = places.get().filter(here);
		readers = corner ? viewports.get().filter(({ element }) => here(element)) : [];
		following = [...composers, ...readers.map(({ element }) => element)]
			.map((element) => followPlace(element, notice, place));
		// autoUpdate calls place immediately for each element it follows.
		if (!following.length) place();
	};
	const unsubscribe = places.subscribe(follow);
	const stopReading = corner ? viewports.subscribe(follow) : undefined;
	follow();
	return () => {
		unsubscribe();
		stopReading?.();
		unfollow();
		for (const reader of readers) reader.update(null);
		if (lift) notice.style.marginBottom = "";
	};
}
