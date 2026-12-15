import { type RefObject, useLayoutEffect, useState } from "react";

/** The row width answers needed, for the answers they were. */
interface Stacked {
	readonly answers: string;
	readonly rowWidth: number;
}

/**
 * Whether a card's answers stand in one full-width column: they do once
 * they no longer fit beside each other on one row, so none stands apart on
 * a row of its own, and go back to a row once the card is wide enough for
 * them again. `answers` names what they say; other words measure afresh.
 * The answers are `container`'s children.
 */
export function useStackedAnswers(
	container: RefObject<HTMLElement | null>,
	answers: string,
): boolean {
	const [stacked, setStacked] = useState<Stacked>();
	const isStacked = stacked?.answers === answers;
	useLayoutEffect(() => {
		const element = container.current;
		if (!element) return;
		const measure = () => {
			const shown = [...element.children] as HTMLElement[];
			if (shown.length < 2) return;
			if (isStacked) {
				if (element.clientWidth >= (stacked?.rowWidth ?? 0))
					setStacked(undefined);
				return;
			}
			const top = shown[0].offsetTop;
			if (shown.every((answer) => answer.offsetTop === top)) return;
			const gap = Number.parseFloat(getComputedStyle(element).columnGap) || 0;
			const rowWidth =
				shown.reduce((width, answer) => width + answer.offsetWidth, 0) +
				gap * (shown.length - 1);
			setStacked({ answers, rowWidth });
		};
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [container, answers, isStacked, stacked?.rowWidth]);
	return isStacked;
}
