import { type RefObject, useLayoutEffect } from "react";
import {
	type DockedTerminalLift,
	layOutDockedTerminal,
	scrollDockedTerminal,
} from "@/lib/terminal/geometry/dockedTerminalLift";

const WHEEL_LINE_PX = 16;

/** The lower edge of the last row with text, in the text layer's own
 * coordinates. */
function lastTextBottom(grid: HTMLElement): number {
	const rows = grid.querySelectorAll<HTMLElement>(".terminal-viewport-row");
	for (let index = rows.length - 1; index >= 0; index -= 1) {
		const row = rows[index];
		if (row?.textContent?.trim()) return row.offsetTop + row.offsetHeight;
	}
	return 0;
}

/** Keeps a terminal readable while a message is docked below it, without
 * touching its session.
 *
 * `grid` is the box its rows and columns were measured for. It keeps at least
 * that height: docking a message resizes no session, and one that ended can't
 * reflow when its pane gets smaller. `surface` is what is left to see of it.
 * The text layer is raised inside the box (`--terminal-lift`), so what the
 * terminal draws at its own top, such as find or a refused input, stays where
 * it is; `--terminal-under-dock` is how much of the box the message hides. */
export function useDockedTerminalLift(
	surfaceRef: RefObject<HTMLElement | null>,
	gridRef: RefObject<HTMLElement | null>,
	docked: boolean,
): void {
	useLayoutEffect(() => {
		const surface = surfaceRef.current;
		const grid = gridRef.current;
		if (!docked || !surface || !grid) return;
		// Exact, not offsetHeight: half a pixel can be one row more.
		grid.style.minHeight = `${grid.getBoundingClientRect().height}px`;
		let state: DockedTerminalLift = { lift: 0, following: true };
		const show = (next: DockedTerminalLift) => {
			state = next;
			surface.style.setProperty("--terminal-lift", `${next.lift}px`);
			surface.style.setProperty(
				"--terminal-under-dock",
				`${Math.max(0, grid.offsetHeight - surface.clientHeight)}px`,
			);
		};
		const layOut = () =>
			show(layOutDockedTerminal(state, lastTextBottom(grid), surface.clientHeight));
		let frame = 0;
		const layOutSoon = () => {
			frame ||= requestAnimationFrame(() => {
				frame = 0;
				layOut();
			});
		};
		const onWheel = (event: WheelEvent) => {
			if (event.ctrlKey || event.deltaY === 0) return;
			const unit =
				event.deltaMode === WheelEvent.DOM_DELTA_LINE
					? WHEEL_LINE_PX
					: event.deltaMode === WheelEvent.DOM_DELTA_PAGE
						? surface.clientHeight
						: 1;
			const next = scrollDockedTerminal(
				state,
				event.deltaY * unit,
				lastTextBottom(grid),
				surface.clientHeight,
			);
			if (!next) return;
			event.preventDefault();
			event.stopPropagation();
			show(next);
		};
		layOut();
		// The message may grow, the pane change size, a live session print on.
		const resized =
			typeof ResizeObserver === "undefined"
				? undefined
				: new ResizeObserver(layOut);
		resized?.observe(surface);
		const printed = new MutationObserver(layOutSoon);
		printed.observe(grid, { childList: true, characterData: true, subtree: true });
		surface.addEventListener("wheel", onWheel, { capture: true, passive: false });
		return () => {
			cancelAnimationFrame(frame);
			resized?.disconnect();
			printed.disconnect();
			surface.removeEventListener("wheel", onWheel, { capture: true });
			grid.style.removeProperty("min-height");
			surface.style.removeProperty("--terminal-lift");
			surface.style.removeProperty("--terminal-under-dock");
		};
	}, [surfaceRef, gridRef, docked]);
}
