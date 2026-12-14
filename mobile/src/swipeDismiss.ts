/**
 * Swipe a card left to dismiss it (#1958).
 *
 * Home scrolls up and down under the same finger, so a card moves only once
 * the drag is clearly sideways (`swipeIntent`): past [`SWIPE_INTENT_PX`] of
 * travel, at least twice as far across as down, and to the left. Any other
 * drag is the scroll's, or pull-to-refresh's, for the rest of that touch.
 *
 * Let go short of [`SWIPE_DISMISS_RATIO`] of the card's width and it springs
 * back; past it, or on a fling (`swipeDismisses`), it leaves: it slides out,
 * then its height closes and the cards below move up (`leaveCard`, which a
 * close button calls too). Its `dismiss` runs once it has gone. Motion reads
 * the stylesheet's tokens, so with reduced motion the card just goes.
 *
 * # A redraw under the finger
 *
 * `app.ts` render() rebuilds home whenever a computer's list changes, which
 * can land mid-swipe. A touch keeps the target it started on, so the gesture
 * goes on listening there and moves the card drawn for the same key now:
 * every draw registers its card (`bindSwipeDismiss`) and takes over a swipe
 * or a leave under way.
 */

import "./swipeDismiss.css";

/** How far a finger travels before the drag says which way it goes. */
export const SWIPE_INTENT_PX = 10;
/** How much of the card's width a drag must cross to dismiss it. */
export const SWIPE_DISMISS_RATIO = 0.4;
/** A leftward flick at least this fast dismisses from any distance. */
export const SWIPE_FLING_PX_PER_MS = 0.5;
/** The stretch of recent movement a fling's speed is read over. */
const FLING_SAMPLE_MS = 80;

/** What a drag that moved `dx` across and `dy` down so far is. */
export function swipeIntent(
	dx: number,
	dy: number,
): "undecided" | "swipe" | "other" {
	if (Math.hypot(dx, dy) < SWIPE_INTENT_PX) return "undecided";
	return dx < 0 && -dx >= 2 * Math.abs(dy) ? "swipe" : "other";
}

/** Whether letting go `offset` px from rest (≤ 0) at `velocity` px/ms
 * (negative leftward) dismisses a card `width` px wide. */
export function swipeDismisses(
	offset: number,
	width: number,
	velocity: number,
): boolean {
	return (
		-offset >= width * SWIPE_DISMISS_RATIO ||
		(offset < 0 && velocity <= -SWIPE_FLING_PX_PER_MS)
	);
}

type Sample = { readonly x: number; readonly at: number };

/** The samples from the last stretch a fling is read over, before `at`. */
function recent(samples: readonly Sample[], at: number): Sample[] {
	return samples.filter((sample) => at - sample.at <= FLING_SAMPLE_MS);
}

/** Across, in px/ms, over `samples`; still when there is no stretch to read. */
function speed(samples: readonly Sample[]): number {
	const first = samples[0];
	const last = samples[samples.length - 1];
	return first && last && last.at > first.at
		? (last.x - first.x) / (last.at - first.at)
		: 0;
}

/** What a card under way is doing, by its key, kept across redraws. */
type Motion =
	| { readonly kind: "drag"; offset: number }
	| { readonly kind: "leave" };

const motions = new Map<string, Motion>();
/** The card drawn last for each key: the one a gesture under way moves. */
const drawn = new Map<string, HTMLElement>();

function paint(card: HTMLElement, motion: Motion | undefined): void {
	if (motion?.kind === "leave") {
		// Taken over mid-leave: already gone.
		card.hidden = true;
		return;
	}
	card.toggleAttribute("data-swiping", motion !== undefined);
	card.style.transform =
		motion && motion.offset < 0 ? `translateX(${motion.offset}px)` : "";
}

/** The longest transition `node` runs now, in ms. */
function transitionMs(node: HTMLElement): number {
	const { transitionDuration } = getComputedStyle(node);
	return Math.max(
		0,
		...transitionDuration
			.split(",")
			.map(
				(value) =>
					Number.parseFloat(value) * (value.trim().endsWith("ms") ? 1 : 1000),
			)
			.filter(Number.isFinite),
	);
}

/** Runs `then` once `node`'s transition ends, or once it would have: a node
 * a redraw removed sends no `transitionend`. */
function afterTransition(node: HTMLElement, then: () => void): void {
	let settled = false;
	const settle = () => {
		if (settled) return;
		settled = true;
		node.removeEventListener("transitionend", ended);
		clearTimeout(timer);
		then();
	};
	const ended = (event: TransitionEvent) => {
		if (event.target === node) settle();
	};
	node.addEventListener("transitionend", ended);
	const timer = setTimeout(settle, transitionMs(node) + 50);
}

/** Closes `node`'s height and the list's gap beside it, so what follows moves up. */
function collapse(node: HTMLElement, then: () => void): void {
	const list = node.parentElement;
	const gap = list ? Number.parseFloat(getComputedStyle(list).rowGap) || 0 : 0;
	node.style.height = `${node.getBoundingClientRect().height}px`;
	void node.offsetHeight;
	node.toggleAttribute("data-collapsing", true);
	node.style.height = "0px";
	// The gap before the last card, else the one after it.
	if (gap > 0 && node.previousElementSibling && !node.nextElementSibling)
		node.style.marginBlockStart = `${-gap}px`;
	else if (gap > 0 && node.nextElementSibling)
		node.style.marginBlockEnd = `${-gap}px`;
	afterTransition(node, then);
}

/**
 * The card drawn for `key` slides out, then closes, and `dismiss` runs. The
 * only card in its `section` takes the section with it.
 */
export function leaveCard(
	key: string,
	dismiss: () => void,
	section?: HTMLElement,
): void {
	const card = drawn.get(key);
	if (!card || motions.get(key)?.kind === "leave") return;
	motions.set(key, { kind: "leave" });
	const done = () => {
		motions.delete(key);
		dismiss();
	};
	card.removeAttribute("data-swiping");
	card.toggleAttribute("data-leaving", true);
	// Out past the screen's left edge.
	card.style.transform = `translateX(${-Math.max(card.getBoundingClientRect().right, 1)}px)`;
	afterTransition(card, () => {
		const closing =
			section && section.querySelectorAll("[data-swipe-key]").length === 1
				? section
				: card;
		if (closing.isConnected) collapse(closing, done);
		else done();
	});
}

/**
 * Lets `card`, drawn for `key`, be swiped left to dismiss. Call on every draw:
 * a swipe or a leave under way moves this card from now on.
 */
export function bindSwipeDismiss(
	card: HTMLElement,
	key: string,
	dismiss: () => void,
	section?: HTMLElement,
): void {
	card.dataset.swipeKey = key;
	drawn.set(key, card);
	paint(card, motions.get(key));
	let start: { x: number; y: number } | undefined;
	let intent: ReturnType<typeof swipeIntent> = "undecided";
	let samples: Sample[] = [];
	let swallowClick = false;
	const current = () => drawn.get(key) ?? card;
	const reset = () => {
		start = undefined;
		intent = "undecided";
		samples = [];
	};
	const springBack = () => {
		if (motions.get(key)?.kind !== "drag") return;
		motions.delete(key);
		paint(current(), undefined);
	};

	card.addEventListener(
		"touchstart",
		(event) => {
			if (event.touches.length !== 1 || motions.has(key)) {
				springBack();
				reset();
				return;
			}
			const touch = event.touches[0];
			start = { x: touch.clientX, y: touch.clientY };
			intent = "undecided";
			samples = [{ x: touch.clientX, at: event.timeStamp }];
		},
		{ passive: true },
	);

	// Not passive: once the drag is a swipe, the page must not scroll under it.
	card.addEventListener(
		"touchmove",
		(event) => {
			if (!start || event.touches.length !== 1) {
				springBack();
				reset();
				return;
			}
			const touch = event.touches[0];
			const dx = touch.clientX - start.x;
			if (intent === "undecided") {
				intent = swipeIntent(dx, touch.clientY - start.y);
				// The page already scrolls: the drag is the scroll's.
				if (intent === "swipe" && !event.cancelable) intent = "other";
			}
			if (intent !== "swipe") return;
			event.preventDefault();
			// Pull-to-refresh on the list below never sees a sideways drag.
			event.stopPropagation();
			samples = [
				...recent(samples, event.timeStamp),
				{ x: touch.clientX, at: event.timeStamp },
			];
			const motion: Motion = { kind: "drag", offset: Math.min(0, dx) };
			motions.set(key, motion);
			paint(current(), motion);
		},
		{ passive: false },
	);

	const release = (event: TouchEvent) => {
		const motion = motions.get(key);
		const swiped = intent === "swipe";
		const velocity = speed(recent(samples, event.timeStamp));
		reset();
		if (!swiped || motion?.kind !== "drag") return;
		swallowClick = true;
		setTimeout(() => {
			swallowClick = false;
		}, 400);
		const width = current().getBoundingClientRect().width;
		if (
			event.type === "touchend" &&
			swipeDismisses(motion.offset, width, velocity)
		) {
			motions.delete(key);
			leaveCard(key, dismiss, section);
		} else springBack();
	};
	card.addEventListener("touchend", release, { passive: true });
	card.addEventListener("touchcancel", release, { passive: true });
	// The lift that ends a swipe is not a tap on the card.
	card.addEventListener(
		"click",
		(event) => {
			if (!swallowClick) return;
			swallowClick = false;
			event.preventDefault();
			event.stopPropagation();
		},
		{ capture: true },
	);
}
