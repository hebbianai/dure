// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { CornerNotice } from "@/components/common/CornerNotice";
import { t } from "@/lib/i18n";

const items = Array.from({ length: 20 }, (_, i) => ({ key: String(i), content: String(i) }));
const page = (open: boolean) => (
	<>
		<div data-pane="left"><AgentChatVirtualTimeline items={items} /></div>
		<div data-pane="right"><AgentChatVirtualTimeline items={items} rowsAtEnd /></div>
		{open && <CornerNotice><p>Corner</p></CornerNotice>}
	</>
);
const lists = () => screen.getAllByRole("log").map((log) => log.firstElementChild as HTMLElement);
const jump = () => screen.queryByRole("button", { name: t("agents.chat.scrollToLatest") });
let top: number;

beforeEach(() => {
	top = 300;
	// jsdom has no layout. Use the height the virtualizer actually writes
	// for the scroll range of each 400px pane, with 96px message rows.
	vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
		return this.hasAttribute("data-index") ? 96 : 400;
	});
	vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(400);
	vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(function (this: HTMLElement) {
		return Number.parseFloat((this.firstElementChild as HTMLElement)?.style.height || "0");
	});
	vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
		if (this.closest(".fixed")) return DOMRect.fromRect({ x: 600, y: top, width: 380, height: 420 - top });
		if (this.parentElement?.role === "log")
			return DOMRect.fromRect({ x: this.closest('[data-pane="right"]') ? 500 : 0, width: 500, height: 400 });
		return DOMRect.fromRect();
	});
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

function openPanes() {
	const view = render(page(false));
	const [left, right] = lists();
	for (const list of [left, right]) {
		list.scrollTo = (options?: ScrollToOptions | number, y?: number) => {
			list.scrollTop = (typeof options === "number" ? y : options?.top) ?? 0;
		};
		list.scrollTop = list.scrollHeight - list.clientHeight;
		fireEvent.scroll(list);
	}
	return { left, right, show: (open: boolean) => view.rerender(page(open)) };
}

it("keeps the newest row above a changing corner only in the pane it covers", () => {
	const { left, right, show } = openPanes();
	const height = right.scrollHeight;
	const end = right.scrollTop;
	show(true);
	expect(left.scrollHeight).toBe(height);
	expect(left.scrollTop).toBe(end);
	expect(right.scrollHeight).toBe(height + 100);
	expect(right.scrollTop).toBe(end + 100);
	expect(jump()).toBeNull();
	top = 240;
	fireEvent.resize(window);
	expect(right.scrollTop).toBe(end + 160);
	show(false);
	expect(right.scrollHeight).toBe(height);
	expect(right.scrollTop).toBe(end);
	expect(jump()).toBeNull();
});

it("keeps the reader's place when the card arrives, grows and leaves", () => {
	const { right, show } = openPanes();
	const height = right.scrollHeight;
	right.scrollTop = 72;
	fireEvent.scroll(right);
	show(true);
	expect(right.scrollHeight).toBe(height + 100);
	expect(right.scrollTop).toBe(72);
	top = 180;
	fireEvent.resize(window);
	expect(right.scrollHeight).toBe(height + 220);
	expect(right.scrollTop).toBe(72);
	show(false);
	expect(right.scrollHeight).toBe(height);
	expect(right.scrollTop).toBe(72);
	expect(jump()).toBeTruthy();
});

it("jumps to the new end while the corner is open", () => {
	const { right, show } = openPanes();
	right.scrollTop = 72;
	fireEvent.scroll(right);
	show(true);
	fireEvent.click(jump()!);
	fireEvent.scroll(right);
	expect(right.scrollTop).toBe(right.scrollHeight - right.clientHeight);
	expect(jump()).toBeNull();
});

it("does not measure a pane without a corner in its window", () => {
	const { right, show } = openPanes();
	const measure = vi.fn(right.getBoundingClientRect.bind(right));
	right.getBoundingClientRect = measure;
	const other = document.implementation.createHTMLDocument();
	render(<CornerNotice><p>Other</p></CornerNotice>, { container: other.body.appendChild(other.createElement("div")) });
	fireEvent.resize(window);
	expect(measure).not.toHaveBeenCalled();
	show(true);
	expect(measure).toHaveBeenCalled();
	show(false);
	measure.mockClear();
	fireEvent.resize(window);
	expect(measure).not.toHaveBeenCalled();
});
