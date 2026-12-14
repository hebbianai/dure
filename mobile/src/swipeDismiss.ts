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
 * goes on listening there and moves the card drawn for the same key now: a
 * draw of a card under way (`bindSwipeDismiss`) takes over its swipe, and a
 * leave already under way draws it gone. A card at rest is kept nowhere.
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

/** A card that swipes left to dismiss. */
export interface SwipeDismiss {
	/** Names the card across redraws. */
	readonly key: string;
	/** Runs once the card has gone. */
	readonly dismiss: () => void;
	/** A selector for the container around the card that its last card
	 * closes with. */
	readonly group?: string;
}

/** A finger on the card, before it says which way it goes; then a swipe;
 * then the card leaving. */
type Motion =
	| { readonly kind: "touch" }
	| { readonly kind: "drag"; readonly offset: number }
	| { readonly kind: "leave" };

/** Each card under way, by its key: what it is doing and the card drawn for
 * it last, which a redraw hands over. Kept only from the finger landing until
 * the card is at rest or gone. */
const moving = new Map<string, { motion: Motion; card: HTMLElement }>();

function paint(card: HTMLElement, motion: Motion | undefined): void {
	if (motion?.kind === "leave") {
		// Taken over mid-leave: already gone.
		card.hidden = true;
		return;
	}
	const offset = motion?.kind === "drag" ? motion.offset : 0;
	card.toggleAttribute("data-swiping", motion?.kind === "drag");
	card.style.transform = offset < 0 ? `translateX(${offset}px)` : "";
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
 * `card` slides out, then closes, and its `dismiss` runs. The only card in
 * its `group` takes the group with it.
 */
export function leaveCard(card: HTMLElement, swipe: SwipeDismiss): void {
	const { key } = swipe;
	if (moving.get(key)?.motion.kind === "leave") return;
	moving.set(key, { motion: { kind: "leave" }, card });
	const done = () => {
		moving.delete(key);
		swipe.dismiss();
	};
	card.removeAttribute("data-swiping");
	card.toggleAttribute("data-leaving", true);
	// Out past the screen's left edge.
	card.style.transform = `translateX(${-Math.max(card.getBoundingClientRect().right, 1)}px)`;
	afterTransition(card, () => {
		// A redraw meanwhile drew it gone: nothing is left to close.
		if (!card.isConnected) return done();
		const group = swipe.group ? card.closest<HTMLElement>(swipe.group) : null;
		const alone = group?.querySelectorAll("[data-swipe-key]").length === 1;
		collapse(group && alone ? group : card, done);
	});
}

/**
 * Lets `card` be swiped left to dismiss. Call on every draw: a swipe or a
 * leave under way for the same key moves this card from now on.
 */
export function bindSwipeDismiss(card: HTMLElement, swipe: SwipeDismiss): void {
	const { key } = swipe;
	card.dataset.swipeKey = key;
	const under = moving.get(key);
	if (under) {
		under.card = card;
		paint(card, under.motion);
	}
	let start: { x: number; y: number } | undefined;
	let intent: ReturnType<typeof swipeIntent> = "undecided";
	let samples: Sample[] = [];
	let swallowClick = false;
	const reset = () => {
		start = undefined;
		intent = "undecided";
		samples = [];
	};
	/** The touch ends with no dismissal: a swiped card springs back. */
	const settle = () => {
		const under = moving.get(key);
		if (!under || under.motion.kind === "leave") return;
		moving.delete(key);
		paint(under.card, undefined);
	};

	card.addEventListener(
		"touchstart",
		(event) => {
			const under = moving.get(key)?.motion.kind;
			if (event.touches.length !== 1 || under === "drag" || under === "leave") {
				settle();
				reset();
				return;
			}
			const touch = event.touches[0];
			start = { x: touch.clientX, y: touch.clientY };
			intent = "undecided";
			samples = [{ x: touch.clientX, at: event.timeStamp }];
			// Held from now: a redraw before the drag says which way it goes
			// hands this card over too.
			moving.set(key, { motion: { kind: "touch" }, card });
		},
		{ passive: true },
	);

	// Not passive: once the drag is a swipe, the page must not scroll under it.
	card.addEventListener(
		"touchmove",
		(event) => {
			if (!start || event.touches.length !== 1) {
				settle();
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
			if (intent !== "swipe") {
				if (intent === "other") settle();
				return;
			}
			event.preventDefault();
			// Pull-to-refresh on the list below never sees a sideways drag.
			event.stopPropagation();
			samples = [
				...recent(samples, event.timeStamp),
				{ x: touch.clientX, at: event.timeStamp },
			];
			const motion: Motion = { kind: "drag", offset: Math.min(0, dx) };
			const drag = moving.get(key) ?? { motion, card };
			drag.motion = motion;
			moving.set(key, drag);
			paint(drag.card, motion);
		},
		{ passive: false },
	);

	const release = (event: TouchEvent) => {
		const drag = moving.get(key);
		const swiped = intent === "swipe";
		const velocity = speed(recent(samples, event.timeStamp));
		reset();
		if (!swiped || drag?.motion.kind !== "drag") {
			settle();
			return;
		}
		swallowClick = true;
		setTimeout(() => {
			swallowClick = false;
		}, 400);
		const width = drag.card.getBoundingClientRect().width;
		if (
			event.type === "touchend" &&
			swipeDismisses(drag.motion.offset, width, velocity)
		) {
			moving.delete(key);
			leaveCard(drag.card, swipe);
		} else settle();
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
