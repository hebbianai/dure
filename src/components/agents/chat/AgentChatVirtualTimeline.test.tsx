// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";

const ROW_PX = 40;
const VIEW_PX = 600;

beforeEach(() => {
	vi.useFakeTimers();
	// jsdom has no layout: a viewport of fixed height over rows of fixed height.
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			return this.hasAttribute("data-index") ? ROW_PX : VIEW_PX;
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

it("draws nothing for its own scroll to a new row, and follows a person's", () => {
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
	fireEvent.scroll(scroller);
	settle();

	const before = scroller.scrollTop;
	view.rerender(list(61));
	expect(scroller.scrollTop).toBeGreaterThan(before);
	draws = 0;
	// The browser reports that move, and that it has settled.
	fireEvent.scroll(scroller);
	settle();
	expect(draws).toBe(0);
	expect(screen.queryByText("Row 60")).not.toBeNull();

	scroller.scrollTop = 0;
	fireEvent.scroll(scroller);
	expect(draws).toBeGreaterThan(0);
	expect(screen.queryByText("Row 0")).not.toBeNull();
	expect(screen.queryByText("Row 60")).toBeNull();
});
