// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { stubResizeObserver } from "@/test/resizeObserver";

afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

function openTimeline() {
	// Exercise the virtualizer's WebKit wheel handling in jsdom.
	vi.spyOn(navigator, "userAgent", "get").mockReturnValue(
		"AppleWebKit/605.1.15 Safari/605.1.15",
	);
	const resize = stubResizeObserver();
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
		function (this: HTMLElement) {
			if (this.hidden) return 0;
			return this.hasAttribute("data-index") ? 96 : 400;
		},
	);
	vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
		function (this: Element) {
			return DOMRect.fromRect({
				height: this.textContent === "Earlier" ? 48 : 0,
			});
		},
	);
	const items = Array.from({ length: 30 }, (_, index) => ({
		key: String(index),
		content: `Message ${index}`,
	}));
	const view = render(
		<AgentChatVirtualTimeline items={items} header="Earlier" />,
	);
	const list = screen.getByRole("log").firstElementChild as HTMLElement;
	const layer = list.firstElementChild as HTMLElement;
	Object.defineProperty(list, "scrollHeight", {
		get: () => (list.hidden ? 0 : Number.parseFloat(layer.style.height)),
	});
	list.scrollTo = (options?: ScrollToOptions | number, y?: number) => {
		list.scrollTop = (typeof options === "number" ? y : options?.top) ?? 0;
	};
	const scroll = (top: number) => {
		list.scrollTop = top;
		fireEvent.scroll(list);
	};
	scroll(list.scrollHeight - list.clientHeight);
	const position = (row: HTMLElement) =>
		Number.parseFloat(row.style.top) - list.scrollTop;
	return { list, view, items, scroll, resize, position };
}

it("keeps the first message in place when the last history prepend removes the header", () => {
	const { list, view, items, scroll, resize, position } = openTimeline();
	scroll(0);
	const header = screen.getByText("Earlier");
	const row = screen.getByText("Message 0");
	expect(position(row)).toBe(58);
	view.rerender(
		<AgentChatVirtualTimeline
			items={[{ key: "older", content: "Older" }, ...items]}
		/>,
	);
	fireEvent.scroll(list);
	expect(position(row)).toBe(58);
	resize(header);
	expect(position(row)).toBe(58);
});

it("keeps the reader in place when a measured row above grows after scrolling up", () => {
	const { list, scroll, resize, position } = openTimeline();
	scroll(960);
	const row = screen.getByText("Message 10");
	const above = screen.getByText("Message 8");
	resize(above);
	const before = position(row);
	resize(above, 144);
	expect(position(row)).toBe(before);
	expect(list.scrollTop).toBe(1008);
});

it("applies a held correction when the wheel reaches the top without another scroll event", () => {
	vi.useFakeTimers();
	const { list, scroll, resize } = openTimeline();
	fireEvent.wheel(list);
	scroll(480);
	const above = screen.getByText("Message 2");
	resize(above, 144);
	expect(list.scrollTop).toBe(480);
	scroll(0);
	act(() => {
		vi.advanceTimersToNextFrame();
		vi.advanceTimersToNextFrame();
	});
	expect(list.scrollTop).toBe(48);
});

it("counts a correction only once when a pane hides during a wheel gesture", () => {
	vi.useFakeTimers();
	const { list, scroll, resize, position } = openTimeline();
	fireEvent.wheel(list);
	scroll(960);
	const row = screen.getByText("Message 10");
	const before = position(row);
	const above = screen.getByText("Message 8");
	resize(above, 144);
	expect(list.scrollTop).toBe(960);
	// A wheel event without movement keeps the gesture alive beyond the
	// scroll observer's idle report, which arrives while the pane is hidden.
	act(() => vi.advanceTimersByTime(80));
	fireEvent.wheel(list);
	list.hidden = true;
	act(() => vi.advanceTimersByTime(400));
	list.hidden = false;
	resize(list);
	expect(list.scrollTop).toBe(1008);
	expect(position(row)).toBe(before);
	fireEvent.wheel(list);
	scroll(list.scrollTop - 20);
	act(() => vi.advanceTimersByTime(400));
	expect(position(row)).toBe(before + 20);
});
