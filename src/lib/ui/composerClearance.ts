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

const places = createValueStore<readonly HTMLElement[]>([]);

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

function shownComposers() {
	return places.get().flatMap((element) => {
		// Not displayed, or a drawing of a composer that takes no input.
		if (!takesRoom(element) || element.closest("[inert]")) return [];
		const place = element.getBoundingClientRect();
		const box = element.querySelector('[data-slot="chat-composer"]');
		return [{ place, controls: box?.getBoundingClientRect() ?? place }];
	});
}

/** A ref for an element fixed or absolute at a bottom edge: keeps it above
 * the composers while it is mounted, as they grow, move, come and go. */
export function clearOfComposers(notice: HTMLElement | null) {
	if (!notice) return;
	let lift = 0;
	const place = () => {
		const { top, bottom } = notice.getBoundingClientRect();
		// A column is as wide as its pane; what it shows is not.
		const shown = Array.from(notice.children, (child) => child.getBoundingClientRect());
		const next = noticeLift(
			{
				left: Math.min(...shown.map((box) => box.left)),
				right: Math.max(...shown.map((box) => box.right)),
				top: top + lift,
				bottom: bottom + lift,
			},
			notice.offsetParent?.getBoundingClientRect().top ?? 0,
			shownComposers(),
		);
		if (next === lift) return;
		lift = next;
		notice.style.marginBottom = `${lift}px`;
	};
	let following: (() => void)[] = [];
	const unfollow = () => {
		for (const stop of following) stop();
	};
	const follow = () => {
		unfollow();
		following = places.get().map((composer) => followPlace(composer, notice, place));
		place();
	};
	const unsubscribe = places.subscribe(follow);
	follow();
	return () => {
		unsubscribe();
		unfollow();
	};
}
