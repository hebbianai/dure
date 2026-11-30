// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FoldLine, PaneLabel } from "@/components/ui/pane-line";

afterEach(cleanup);

const fold = () =>
	screen
		.getByRole("region", { name: "Team" })
		.querySelector("details") as HTMLDetailsElement;

describe("FoldLine", () => {
	it("sums a part up on one line and unfolds to its rows", async () => {
		render(
			<FoldLine aria-label="Team" dot={<span>•</span>} summary="Manages 3">
				<p>Row</p>
			</FoldLine>,
		);
		expect(fold().querySelector("summary")?.textContent).toBe("•Manages 3");
		expect(fold().open).toBe(false);
		fireEvent.click(fold().querySelector("summary") as HTMLElement);
		await waitFor(() => expect(fold().open).toBe(true));
		expect(screen.getByText("Row")).toBeTruthy();
	});

	it("follows a caller that owns whether it is open", async () => {
		const onOpenChange = vi.fn();
		const line = (open: boolean) => (
			<FoldLine
				aria-label="Team"
				summary="Manages 3"
				open={open}
				onOpenChange={onOpenChange}
			>
				<p>Row</p>
			</FoldLine>
		);
		const { rerender } = render(line(false));
		expect(fold().open).toBe(false);
		// The caller opens and closes it without a click.
		rerender(line(true));
		expect(fold().open).toBe(true);
		rerender(line(false));
		expect(fold().open).toBe(false);
		// A click asks the caller.
		fireEvent.click(fold().querySelector("summary") as HTMLElement);
		await waitFor(() => expect(onOpenChange).toHaveBeenLastCalledWith(true));
	});
});

/** Lays the fold's scroller out the way a browser would: a window of
 * `clientHeight` over rows `scrollHeight` tall, scrolled to `scrollTop`. */
function layOut(
	scroller: HTMLElement,
	geometry: { clientHeight: number; scrollHeight: number; scrollTop: number },
) {
	for (const [key, value] of Object.entries(geometry)) {
		Object.defineProperty(scroller, key, { configurable: true, value });
	}
	fireEvent.scroll(scroller);
}

describe("FoldLine's capped rows", () => {
	it("fades the end where more rows follow, and lets every row be reached by scrolling", () => {
		const titles = ["One", "Two", "Three", "Four", "Five", "Six", "Seven"];
		render(
			<FoldLine aria-label="Team" summary="Manages 7" defaultOpen>
				<ul>
					{titles.map((title) => (
						<li key={title}>
							<button type="button">{title}</button>
						</li>
					))}
				</ul>
			</FoldLine>,
		);
		const scroller = screen.getByRole("list").parentElement as HTMLElement;
		// Every row is there to scroll or tab to, however few the cap shows.
		expect(
			within(scroller)
				.getAllByRole("button")
				.map((row) => row.textContent),
		).toEqual(titles);

		// Two-line rows overflow the cap: more follow below.
		layOut(scroller, { clientHeight: 200, scrollHeight: 322, scrollTop: 0 });
		expect(scroller.dataset.moreAbove).toBeUndefined();
		expect(scroller.dataset.moreBelow).toBe("true");
		// Part way down, rows are hidden at both ends.
		layOut(scroller, { clientHeight: 200, scrollHeight: 322, scrollTop: 60 });
		expect(scroller.dataset.moreAbove).toBe("true");
		expect(scroller.dataset.moreBelow).toBe("true");
		// At the end, the last row is in view and only the rows above hide.
		layOut(scroller, { clientHeight: 200, scrollHeight: 322, scrollTop: 122 });
		expect(scroller.dataset.moreAbove).toBe("true");
		expect(scroller.dataset.moreBelow).toBeUndefined();
		// Rows that fit fade at neither end.
		layOut(scroller, { clientHeight: 322, scrollHeight: 322, scrollTop: 0 });
		expect(scroller.dataset.moreAbove).toBeUndefined();
		expect(scroller.dataset.moreBelow).toBeUndefined();
	});
});

describe("PaneLabel", () => {
	it("names a part as a heading", () => {
		render(<PaneLabel>Conversation</PaneLabel>);
		expect(screen.getByRole("heading", { name: "Conversation" })).toBeTruthy();
	});
});
