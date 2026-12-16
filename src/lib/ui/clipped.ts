import { type RefObject, useLayoutEffect, useState } from "react";

/** Less than this is rounding, not a cut. */
export const MIN_OVERFLOW_PX = 1;

/** Whether `content` is wider than `viewport` shows, kept as either changes
 * size: a one-line text cut at its end. A text that cuts itself
 * (`truncate`) is both. Nothing is measured while `enabled` is false.
 *
 * Each answer measures the elements the refs hold again: a view that draws
 * the text in another element once it is cut (a line that becomes a
 * disclosure) is measured there, never in the element it left. */
export function useClipped(
	viewportRef: RefObject<HTMLElement | null>,
	contentRef: RefObject<HTMLElement | null> = viewportRef,
	enabled = true,
): boolean {
	const [clipped, setClipped] = useState(false);
	// `clipped`: each answer binds to the elements the refs hold then.
	useLayoutEffect(() => {
		const viewport = viewportRef.current;
		const content = contentRef.current;
		if (!enabled || !viewport || !content) return;
		const measure = () =>
			setClipped(content.scrollWidth - viewport.clientWidth > MIN_OVERFLOW_PX);
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		observer.observe(viewport);
		observer.observe(content);
		return () => observer.disconnect();
	}, [enabled, viewportRef, contentRef, clipped]);
	return clipped;
}
