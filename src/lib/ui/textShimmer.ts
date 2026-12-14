// Moves the light through every shimmering text (TextShimmer, `.chat-shimmer`
// in index.css), with one timer for all of them.
//
// This is not a CSS animation because WebKit can't hand a moving background to
// the compositor, and an animation that needs the main thread wakes every
// other animation of the document each time it moves. With 40 breathing status
// dots, which cost nothing by themselves, one shimmer took 10% of a core (#1599).

/** The light passes in 2.4 s, in steps the eye reads as a drift. */
const STEP_MS = 100;
const STEPS = 24;
const FROM_PERCENT = 130;
const TO_PERCENT = -30;

const HIDDEN_SPACE = '[role="tabpanel"][aria-hidden="true"]';

const startedAt = new Map<HTMLElement, number>();
let timer: ReturnType<typeof setInterval> | null = null;

/** The background position `elapsedMs` into the sweep, which repeats. */
export function shimmerPosition(elapsedMs: number): string {
	const step = Math.floor(elapsedMs / STEP_MS) % STEPS;
	return `${FROM_PERCENT + (step * (TO_PERCENT - FROM_PERCENT)) / STEPS}% 0`;
}

function sweep() {
	if (
		document.hidden ||
		window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
	) {
		return;
	}
	const now = performance.now();
	for (const [element, started] of startedAt) {
		if (element.closest(HIDDEN_SPACE)) continue;
		element.style.backgroundPosition = shimmerPosition(now - started);
	}
}

/** Moves the light through `element` until the returned function is called. */
export function shimmerText(element: HTMLElement): () => void {
	startedAt.set(element, performance.now());
	timer ??= setInterval(sweep, STEP_MS);
	return () => {
		startedAt.delete(element);
		element.style.backgroundPosition = "";
		if (startedAt.size > 0 || timer === null) return;
		clearInterval(timer);
		timer = null;
	};
}
