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
			if (this.textContent === "Replacement") return 144;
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
		Number.parseFloat(row.style.top) +
		(Number.parseFloat(layer.style.transform.slice("translateY(".length)) || 0) -
		list.scrollTop;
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

it("preserves a held prepend when the history header disappears at native zero", () => {
	vi.useFakeTimers();
	const { list, view, items, scroll, resize, position } = openTimeline();
	scroll(0);
	fireEvent.wheel(list);
	const header = screen.getByText("Earlier");
	const row = screen.getByText("Message 0");
	view.rerender(
		<AgentChatVirtualTimeline
			items={[{ key: "older", content: "Older" }, ...items]}
		/>,
	);
	expect(position(row)).toBe(58);
	resize(header);
	expect(position(row)).toBe(58);
	act(() => vi.advanceTimersByTime(400));
	expect(list.scrollTop).toBe(48);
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

it("does not replace the reading position with a hidden jump's zero range", () => {
	const { list, view, items, scroll, resize } = openTimeline();
	scroll(960);
	list.hidden = true;
	resize(list);
	view.rerender(
		<AgentChatVirtualTimeline
			items={items}
			header="Earlier"
			showRow={{ key: "18", token: 1 }}
		/>,
	);
	// TeamTimeline clears the request as soon as it has been passed on.
	view.rerender(<AgentChatVirtualTimeline items={items} header="Earlier" />);
	list.hidden = false;
	resize(list);
	expect(list.scrollTop).toBe(58 + 18 * 96 + 48 - 200);
});

it("keeps a jump in place if the pane hides before scroll reconciliation", () => {
	vi.useFakeTimers();
	const { list, view, items, scroll, resize } = openTimeline();
	scroll(960);
	view.rerender(
		<AgentChatVirtualTimeline
			items={items}
			header="Earlier"
			showRow={{ key: "18", token: 1 }}
		/>,
	);
	const target = list.scrollTop;
	expect(target).toBeGreaterThan(960);
	list.hidden = true;
	act(() => vi.advanceTimersToNextFrame());
	resize(list);
	act(() => vi.advanceTimersByTime(400));
	list.hidden = false;
	resize(list);
	expect(list.scrollTop).toBe(target);
});

it("shows each streamed line at the end while wheel events bubble from inside the answer", () => {
	vi.useFakeTimers();
	const { list, resize, position } = openTimeline();
	const tail = screen.getByText("Message 29");
	const bottom = () => position(tail) + tail.offsetHeight;
	expect(bottom()).toBe(list.clientHeight);
	for (const height of [144, 192, 240, 288]) {
		fireEvent.wheel(tail);
		resize(tail, height);
		expect(bottom()).toBe(list.clientHeight);
		act(() => vi.advanceTimersByTime(80));
		expect(bottom()).toBe(list.clientHeight);
	}
	act(() => vi.advanceTimersByTime(400));
	expect(bottom()).toBe(list.clientHeight);
});

it.each([false, true])("reveals a new history header at the top (wheel %s)", (wheel) => {
	const { list, view, items, scroll, resize, position } = openTimeline();
	const header = screen.getByText("Earlier");
	view.rerender(<AgentChatVirtualTimeline items={items} />);
	resize(header);
	scroll(0);
	if (wheel) fireEvent.wheel(list);
	view.rerender(<AgentChatVirtualTimeline items={items} header="Earlier" />);
	resize(header);
	expect(list.scrollTop).toBe(0);
	expect(position(screen.getByText("Message 0"))).toBe(58);
});

it("keeps the header above the first row during a held correction just below the top", () => {
	vi.useFakeTimers();
	const { list, view, items, scroll, resize, position } = openTimeline();
	const header = screen.getByText("Earlier");
	view.rerender(<AgentChatVirtualTimeline items={items} />);
	resize(header);
	scroll(16);
	fireEvent.wheel(list);
	view.rerender(<AgentChatVirtualTimeline items={items} header="Earlier" />);
	resize(header);
	const row = screen.getByText("Message 0");
	expect(position(row)).toBe(-6);
	expect(position(header) + 48).toBe(position(row));
	act(() => vi.advanceTimersByTime(400));
	expect(position(row)).toBe(-6);
	expect(position(header) + 48).toBe(position(row));
});

it("measures newly mounted rows immediately after scrolling ended while hidden", () => {
	vi.useFakeTimers();
	const { list, view, items, scroll, resize } = openTimeline();
	scroll(960);
	list.hidden = true;
	resize(list);
	act(() => vi.advanceTimersByTime(400));
	list.hidden = false;
	resize(list);
	const before = list.scrollHeight;
	view.rerender(
		<AgentChatVirtualTimeline
			items={items.map((item, i) =>
				i === 11 ? { key: "replacement", content: "Replacement" } : item,
			)}
			header="Earlier"
		/>,
	);
	expect(list.scrollHeight).toBe(before + 48);
	expect(list.scrollTop).toBe(960);
});

it("corrects the first stale height of a remounted row spanning the top only once", () => {
	const { list, scroll, resize } = openTimeline();
	scroll(960);
	const row = screen.getByText("Message 9");
	resize(row, 100);
	scroll(2200);
	expect(row.isConnected).toBe(false);
	scroll(960);
	const back = screen.getByText("Message 9");
	resize(back, 148);
	expect(list.scrollTop).toBe(1008);
	resize(back, 196);
	expect(list.scrollTop).toBe(1008);
});

it("moves the header with a held page even when row zero is outside overscan", () => {
	vi.useFakeTimers();
	const { list, view, items, scroll, position } = openTimeline();
	scroll(0);
	fireEvent.wheel(list);
	const page = Array.from({ length: 12 }, (_, i) => ({
		key: `older-${i}`,
		content: `Older ${i}`,
	}));
	view.rerender(
		<AgentChatVirtualTimeline items={[...page, ...items]} header="Earlier" />,
	);
	expect(screen.queryByText("Older 0")).toBeNull();
	const header = screen.getByText("Earlier");
	const row = screen.getByText("Message 0");
	expect(position(row)).toBe(58);
	expect(position(header)).toBe(10 - page.length * 96);
	act(() => vi.advanceTimersByTime(400));
	expect(position(header)).toBe(10 - page.length * 96);
	expect(position(row)).toBe(58);
});

it.each([false, true])(
	"anchors a prepend when a header measurement is batched (withdrawn %s)",
	(withdrawn) => {
		const { list, view, items, scroll, resize, position } = openTimeline();
		const header = screen.getByText("Earlier");
		view.rerender(<AgentChatVirtualTimeline items={items} />);
		resize(header);
		scroll(0);
		const row = screen.getByText("Message 0");
		const before = position(row);
		const prepend = () =>
			view.rerender(
				<AgentChatVirtualTimeline
					items={[{ key: "older", content: "Older" }, ...items]}
					header={withdrawn ? undefined : "Loading"}
				/>,
			);
		const measure = vi.spyOn(header, "getBoundingClientRect");
		act(() => {
			measure.mockReturnValue(DOMRect.fromRect({ height: 28 }));
			resize(header);
			if (withdrawn) {
				measure.mockReturnValue(DOMRect.fromRect({ height: 0 }));
				resize(header);
			} else {
				prepend();
			}
		});
		if (withdrawn) prepend();
		expect(position(row)).toBe(before);
		expect(list.scrollTop).toBe(96 + (withdrawn ? 0 : 28));
	},
);

function jumpToMessage() {
	const timeline = openTimeline();
	const { view, items, list, scroll } = timeline;
	scroll(960);
	view.rerender(
		<AgentChatVirtualTimeline
			items={items}
			header="Earlier"
			showRow={{ key: "18", token: 1 }}
		/>,
	);
	fireEvent.scroll(list);
	view.rerender(<AgentChatVirtualTimeline items={items} header="Earlier" />);
	return { ...timeline, target: screen.getByText("Message 18") };
}

it("finishes centering a resized target after the pane hides during a jump", () => {
	vi.useFakeTimers();
	const { list, resize, position, target } = jumpToMessage();
	resize(target, 192);
	list.hidden = true;
	resize(list);
	act(() => vi.advanceTimersByTime(400));
	list.hidden = false;
	resize(list);
	expect(position(target) + target.offsetHeight / 2).toBe(list.clientHeight / 2);
});

it("does not resume a jump after the reader scrolls away before settlement", () => {
	vi.useFakeTimers();
	const { list, resize, scroll } = jumpToMessage();
	const reading = list.scrollTop - 16;
	scroll(reading);
	list.hidden = true;
	resize(list);
	list.hidden = false;
	resize(list);
	expect(list.scrollTop).toBe(reading);
});

it("does not repeat a settled jump when the viewport changes", async () => {
	vi.useFakeTimers();
	const { list, resize, target } = jumpToMessage();
	await act(() => vi.advanceTimersByTimeAsync(400));
	const reading = list.scrollTop;
	resize(target, 192);
	resize(list);
	expect(list.scrollTop).toBe(reading);
});
