import { type RefObject, useLayoutEffect } from "react";
import {
	type DockedTerminalLift,
	layOutDockedTerminal,
	scrollDockedTerminal,
} from "@/lib/terminal/geometry/dockedTerminalLift";

const WHEEL_LINE_PX = 16;

const FOLLOWS_TAIL = "data-terminal-follows-tail";
const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta"]);

function lastRowWithText(grid: HTMLElement): HTMLElement | undefined {
	const rows = grid.querySelectorAll<HTMLElement>(".terminal-viewport-row");
	for (let index = rows.length - 1; index >= 0; index -= 1) {
		const row = rows[index];
		if (row?.textContent?.trim()) return row;
	}
	return undefined;
}

/** Keeps a terminal readable while a message is docked below it, without
 * touching its session.
 *
 * `grid` is the box its rows and columns were measured for. It keeps at least
 * that height: docking a message resizes no session, and one that ended can't
 * reflow when its pane gets smaller. `surface` is what is left to see of it.
 * The text layer is raised inside the box (`--terminal-raised`, a `translate`:
 * a resize holds the layer by its other properties), so what the terminal draws
 * at its own top, such as find or a refused input, stays where it is.
 * `--terminal-under-dock` is how much of the box the message hides. */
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
		let followedTail = true;
		const textBottom = () => {
			const row = lastRowWithText(grid);
			if (!row) return 0;
			// Where the row would be if it were not raised.
			const raised =
				row.getBoundingClientRect().bottom - grid.getBoundingClientRect().top;
			return raised + state.lift;
		};
		const show = (next: DockedTerminalLift) => {
			state = next;
			surface.style.setProperty(
				"--terminal-raised",
				next.lift > 0 ? `0 ${-next.lift}px` : "none",
			);
			surface.style.setProperty(
				"--terminal-under-dock",
				`${Math.max(0, grid.offsetHeight - surface.clientHeight)}px`,
			);
		};
		const layOut = () => {
			// Back at the end of its history, however a person got there.
			const followsTail =
				grid.querySelector(`[${FOLLOWS_TAIL}]`)?.getAttribute(FOLLOWS_TAIL) !==
				"false";
			if (followsTail && !followedTail) state = { ...state, following: true };
			followedTail = followsTail;
			show(layOutDockedTerminal(state, textBottom(), surface.clientHeight));
		};
		let frame = 0;
		const layOutSoon = () => {
			frame ||= requestAnimationFrame(() => {
				frame = 0;
				layOut();
			});
		};
		const onWheel = (event: WheelEvent) => {
			// A pinch, and a turn that is rather sideways, are not for this.
			if (event.ctrlKey || Math.abs(event.deltaY) <= Math.abs(event.deltaX))
				return;
			const unit =
				event.deltaMode === WheelEvent.DOM_DELTA_LINE
					? WHEEL_LINE_PX
					: event.deltaMode === WheelEvent.DOM_DELTA_PAGE
						? surface.clientHeight
						: 1;
			const next = scrollDockedTerminal(
				state,
				event.deltaY * unit,
				textBottom(),
				surface.clientHeight,
			);
			if (!next) return;
			event.preventDefault();
			event.stopPropagation();
			show(next);
		};
		// Typing goes on at the end, so the end is what a person has to see.
		const onKeyDown = (event: KeyboardEvent) => {
			if (event.metaKey || event.ctrlKey || event.altKey) return;
			if (MODIFIER_KEYS.has(event.key) || state.following) return;
			state = { ...state, following: true };
			layOut();
		};
		layOut();
		// The message may grow, the pane change size, a live session print on.
		const resized =
			typeof ResizeObserver === "undefined"
				? undefined
				: new ResizeObserver(layOut);
		resized?.observe(surface);
		const printed = new MutationObserver(layOutSoon);
		printed.observe(grid, {
			childList: true,
			characterData: true,
			subtree: true,
			attributes: true,
			attributeFilter: [FOLLOWS_TAIL],
		});
		surface.addEventListener("wheel", onWheel, { capture: true, passive: false });
		surface.addEventListener("keydown", onKeyDown, { capture: true });
		return () => {
			cancelAnimationFrame(frame);
			resized?.disconnect();
			printed.disconnect();
			surface.removeEventListener("wheel", onWheel, { capture: true });
			surface.removeEventListener("keydown", onKeyDown, { capture: true });
			grid.style.removeProperty("min-height");
			surface.style.removeProperty("--terminal-raised");
			surface.style.removeProperty("--terminal-under-dock");
		};
	}, [surfaceRef, gridRef, docked]);
}
