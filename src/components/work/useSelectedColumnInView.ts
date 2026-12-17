import { type RefObject, useEffect, useLayoutEffect, useRef } from "react";
import {
	type WorkColumnSpan,
	workColumnInView,
	workColumnWhole,
} from "@/lib/work/workColumnScroll";

/** The detail's view and the selected column in it, along its sideways
 * scroll; undefined while the selection has no column there. */
interface Placement {
	readonly view: WorkColumnSpan;
	readonly column: WorkColumnSpan;
}

function placementOf(
	scroller: HTMLElement | null,
	selected: string | null,
): Placement | undefined {
	const column =
		selected === null
			? null
			: scroller?.querySelector<HTMLElement>(
					`[data-work-column="${CSS.escape(selected)}"]`,
				);
	if (!scroller || !column) return undefined;
	const origin = scroller.getBoundingClientRect().left - scroller.scrollLeft;
	const box = column.getBoundingClientRect();
	return {
		view: { start: scroller.scrollLeft, size: scroller.clientWidth },
		column: { start: box.left - origin, size: box.width },
	};
}

/** Keeps the selected column in the Work detail's view: brought in when the
 * selection changes, and whole again after the detail's width changes (the
 * side panel opening or closing, the window resizing) when it was whole
 * before or is the only column. Pinned columns beside it keep their order,
 * and scroll sideways when they do not fit. */
export function useSelectedColumnInView(
	scroller: RefObject<HTMLElement | null>,
	selected: string | null,
	columns: readonly { readonly key: string }[],
): void {
	// Whether the selected column stood whole when the view was last placed,
	// by the person or here: a width change keeps what it was before.
	const whole = useRef(false);
	const alone = columns.length === 1;
	const order = columns.map((column) => column.key).join("\n");

	// A newly selected agent is brought into view, in a column of its own or
	// one already pinned.
	useLayoutEffect(() => {
		const placed = placementOf(scroller.current, selected);
		if (placed && scroller.current) {
			scroller.current.scrollLeft = workColumnInView(placed.view, placed.column);
		}
	}, [scroller, selected]);

	// Columns opening, closing or moving beside it move it without a scroll:
	// measured again whenever their order changes.
	useLayoutEffect(() => {
		const placed = placementOf(scroller.current, selected);
		whole.current = !!placed && workColumnWhole(placed.view, placed.column);
	}, [scroller, selected, order]);

	useEffect(() => {
		const element = scroller.current;
		if (!element || selected === null) return;
		const remember = () => {
			const placed = placementOf(element, selected);
			whole.current = !!placed && workColumnWhole(placed.view, placed.column);
		};
		const resized = new ResizeObserver(() => {
			const placed = placementOf(element, selected);
			if (!placed || !(whole.current || alone)) return;
			element.scrollLeft = workColumnInView(placed.view, placed.column);
			remember();
		});
		element.addEventListener("scroll", remember, { passive: true });
		resized.observe(element);
		return () => {
			element.removeEventListener("scroll", remember);
			resized.disconnect();
		};
	}, [scroller, selected, alone]);
}
