// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";

/** What the list takes an unmeasured row for, so measuring moves nothing. */
const ROW_PX = 96;
const VIEW_PX = 600;

beforeEach(() => {
	vi.useFakeTimers();
	// jsdom has no layout: a viewport of fixed height over rows of fixed height,
	// as tall as the list says they are together.
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? ROW_PX : VIEW_PX;
		},
	);
	vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(VIEW_PX);
	vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(
		function (this: Element) {
			const content = this.firstElementChild as HTMLElement | null;
			return Math.max(VIEW_PX, Number.parseFloat(content?.style.height ?? "") || 0);
		},
	);
	Element.prototype.scrollTo = function (this: Element, options?: unknown) {
		this.scrollTop = (options as ScrollToOptions).top ?? 0;
	} as typeof Element.prototype.scrollTo;
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

it("draws the rows its own scroll brings, and nothing more when that settles", () => {
	let draws = 0;
	const list = (count: number) => (
		<Profiler id="list" onRender={() => (draws += 1)}>
			<AgentChatVirtualTimeline
				items={Array.from({ length: count }, (_, index) => ({
					key: `row-${index}`,
					content: <p>Row {index}</p>,
				}))}
			/>
		</Profiler>
	);
	const settle = () => act(() => vi.advanceTimersByTime(1_000));
	const view = render(list(60));
	const scroller = screen.getByRole("log").firstElementChild as HTMLElement;

	for (const count of [61, 62]) {
		const before = scroller.scrollTop;
		view.rerender(list(count));
		expect(scroller.scrollTop).toBeGreaterThan(before);
		draws = 0;
		// The browser reports the move a frame later.
		fireEvent.scroll(scroller);
		expect(screen.queryByText(`Row ${count - 1}`)).not.toBeNull();
		expect(draws).toBe(1);
		settle();
		expect(draws).toBe(1);
	}

	// A person's scroll is followed as before, to the moment it settles.
	draws = 0;
	scroller.scrollTop = 0;
	fireEvent.scroll(scroller);
	expect(screen.queryByText("Row 0")).not.toBeNull();
	expect(screen.queryByText("Row 61")).toBeNull();
	const moving = draws;
	settle();
	expect(draws).toBeGreaterThan(moving);
});
