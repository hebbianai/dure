import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	bindSwipeDismiss,
	SWIPE_DISMISS_RATIO,
	SWIPE_FLING_PX_PER_MS,
	SWIPE_INTENT_PX,
	swipeDismisses,
	swipeIntent,
} from "./swipeDismiss";

describe("swipeIntent", () => {
	it("waits for some travel, then takes only a clearly leftward drag", () => {
		expect(SWIPE_INTENT_PX).toBe(10);
		expect(swipeIntent(-6, 2)).toBe("undecided");
		expect(swipeIntent(-12, 0)).toBe("swipe");
		expect(swipeIntent(-20, 10)).toBe("swipe");
		// Diagonal, down, or to the right: the scroll's.
		expect(swipeIntent(-20, 11)).toBe("other");
		expect(swipeIntent(0, 14)).toBe("other");
		expect(swipeIntent(14, 0)).toBe("other");
	});
});

describe("swipeDismisses", () => {
	it("dismisses past 40% of the width or on a leftward fling", () => {
		expect(SWIPE_DISMISS_RATIO).toBe(0.4);
		expect(swipeDismisses(-120, 300, 0)).toBe(true);
		expect(swipeDismisses(-119, 300, 0)).toBe(false);
		expect(swipeDismisses(-30, 300, -SWIPE_FLING_PX_PER_MS)).toBe(true);
		expect(swipeDismisses(-30, 300, -SWIPE_FLING_PX_PER_MS / 2)).toBe(false);
		// Flicked back toward rest, or never moved: it stays.
		expect(swipeDismisses(-100, 300, SWIPE_FLING_PX_PER_MS)).toBe(false);
		expect(swipeDismisses(0, 300, -2)).toBe(false);
	});
});

describe("bindSwipeDismiss", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	let nextKey = 0;
	const touchList = (points: readonly { x: number; y: number }[]) =>
		Object.assign(
			points.map((point, identifier) => ({
				identifier,
				clientX: point.x,
				clientY: point.y,
			})),
			{ item: (index: number) => points[index] ?? null },
		);
	function touch(
		node: HTMLElement,
		type: string,
		points: readonly { x: number; y: number }[],
		at: number,
		cancelable = true,
	): Event {
		const event = new Event(type, { bubbles: true, cancelable });
		Object.defineProperty(event, "touches", {
			value: touchList(type === "touchend" ? [] : points),
		});
		Object.defineProperty(event, "timeStamp", { value: at });
		node.dispatchEvent(event);
		return event;
	}
	function card(): HTMLElement {
		const list = document.createElement("ul");
		const node = document.createElement("li");
		node.getBoundingClientRect = () =>
			({
				width: 300,
				height: 58,
				right: 312,
				left: 12,
				top: 0,
				bottom: 58,
			}) as DOMRect;
		list.append(node, document.createElement("li"));
		document.body.replaceChildren(list);
		return node;
	}
	function bound() {
		nextKey += 1;
		const key = `card-${nextKey}`;
		const node = card();
		const dismiss = vi.fn();
		bindSwipeDismiss(node, { key, dismiss });
		return { key, node, dismiss };
	}
	/** A drag from x 200 along `xs`, one move every 16 ms. */
	function drag(
		node: HTMLElement,
		xs: readonly number[],
		y = 20,
		release = true,
	): Event[] {
		touch(node, "touchstart", [{ x: 200, y: 20 }], 0);
		const moves = xs.map((x, index) =>
			touch(node, "touchmove", [{ x, y }], 16 * (index + 1)),
		);
		if (release) touch(node, "touchend", [], 16 * xs.length + 100);
		return moves;
	}

	it("lets a vertical drag scroll and never moves the card", async () => {
		const { node, dismiss } = bound();
		const moves = drag(node, [198, 190, 150, 100], 90);
		expect(moves.some((move) => move.defaultPrevented)).toBe(false);
		expect(node.style.transform).toBe("");
		await vi.advanceTimersByTimeAsync(500);
		expect(dismiss).not.toHaveBeenCalled();
	});

	it("follows a sideways drag, then springs back from a short slow one", async () => {
		const { node, dismiss } = bound();
		const moves = drag(node, [195, 185, 160, 140], 20, false);
		expect(moves[moves.length - 1].defaultPrevented).toBe(true);
		expect(node.style.transform).toBe("translateX(-60px)");
		expect(node.hasAttribute("data-swiping")).toBe(true);
		touch(node, "touchend", [], 400);
		expect(node.style.transform).toBe("");
		expect(node.hasAttribute("data-swiping")).toBe(false);
		// The lift that ended it opens nothing.
		const click = new MouseEvent("click", { bubbles: true, cancelable: true });
		node.dispatchEvent(click);
		expect(click.defaultPrevented).toBe(true);
		await vi.advanceTimersByTimeAsync(500);
		expect(dismiss).not.toHaveBeenCalled();
	});

	it("leaves past 40% of its width, and dismisses once it has gone", async () => {
		const { node, dismiss } = bound();
		drag(node, [190, 150, 100, 70]);
		expect(node.hasAttribute("data-leaving")).toBe(true);
		expect(node.style.transform).toBe("translateX(-312px)");
		expect(dismiss).not.toHaveBeenCalled();
		await vi.advanceTimersByTimeAsync(60);
		expect(node.hasAttribute("data-collapsing")).toBe(true);
		await vi.advanceTimersByTimeAsync(60);
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("leaves on a fast flick from a short distance", async () => {
		const { node, dismiss } = bound();
		touch(node, "touchstart", [{ x: 200, y: 20 }], 0);
		touch(node, "touchmove", [{ x: 185, y: 20 }], 10);
		touch(node, "touchmove", [{ x: 165, y: 20 }], 30);
		touch(node, "touchend", [], 40);
		expect(node.hasAttribute("data-leaving")).toBe(true);
		await vi.advanceTimersByTimeAsync(200);
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("leaves the touch to a page that is already scrolling, and to two fingers", () => {
		const { node } = bound();
		touch(node, "touchstart", [{ x: 200, y: 20 }], 0);
		touch(node, "touchmove", [{ x: 150, y: 20 }], 16, false);
		touch(node, "touchmove", [{ x: 100, y: 20 }], 32);
		expect(node.style.transform).toBe("");
		touch(node, "touchend", [], 40);

		touch(
			node,
			"touchstart",
			[
				{ x: 200, y: 20 },
				{ x: 250, y: 60 },
			],
			100,
		);
		touch(
			node,
			"touchmove",
			[
				{ x: 100, y: 20 },
				{ x: 150, y: 60 },
			],
			116,
		);
		expect(node.style.transform).toBe("");
	});

	it("closes the group with its last card, also when a redraw drew both again mid-swipe", async () => {
		nextKey += 1;
		const key = `card-${nextKey}`;
		const draw = () => {
			const group = document.createElement("section");
			group.className = "group";
			const list = document.createElement("ul");
			const node = document.createElement("li");
			node.getBoundingClientRect = () =>
				({
					width: 300,
					height: 58,
					right: 312,
					left: 12,
					top: 0,
					bottom: 58,
				}) as DOMRect;
			list.append(node);
			group.append(list);
			document.body.replaceChildren(group);
			return { group, node };
		};
		const dismiss = vi.fn();
		const first = draw();
		bindSwipeDismiss(first.node, { key, dismiss, group: ".group" });
		drag(first.node, [190, 150], 20, false);
		const redrawn = draw();
		bindSwipeDismiss(redrawn.node, { key, dismiss, group: ".group" });
		touch(first.node, "touchmove", [{ x: 40, y: 20 }], 48);
		touch(first.node, "touchend", [], 150);
		await vi.advanceTimersByTimeAsync(60);
		expect(redrawn.group.hasAttribute("data-collapsing")).toBe(true);
		expect(redrawn.node.hasAttribute("data-collapsing")).toBe(false);
		await vi.advanceTimersByTimeAsync(60);
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("hands the card over to a redraw that lands before the drag says which way it goes", async () => {
		const { key, node, dismiss } = bound();
		touch(node, "touchstart", [{ x: 200, y: 20 }], 0);
		const redrawn = card();
		bindSwipeDismiss(redrawn, { key, dismiss });
		touch(node, "touchmove", [{ x: 185, y: 20 }], 16);
		touch(node, "touchmove", [{ x: 140, y: 20 }], 32);
		expect(redrawn.style.transform).toBe("translateX(-60px)");
		touch(node, "touchmove", [{ x: 60, y: 20 }], 48);
		touch(node, "touchend", [], 150);
		expect(redrawn.hasAttribute("data-leaving")).toBe(true);
		await vi.advanceTimersByTimeAsync(200);
		expect(dismiss).toHaveBeenCalledTimes(1);
	});

	it("keeps nothing after a tap, so the next draw is a card at rest", () => {
		const { key, node } = bound();
		touch(node, "touchstart", [{ x: 200, y: 20 }], 0);
		touch(node, "touchend", [], 80);
		const next = card();
		bindSwipeDismiss(next, { key, dismiss: vi.fn() });
		touch(node, "touchmove", [{ x: 100, y: 20 }], 120);
		expect(next.style.transform).toBe("");
		expect(next.hasAttribute("data-swiping")).toBe(false);
	});

	it("moves the card a redraw put in its place, and dismisses that one", async () => {
		const { key, node, dismiss } = bound();
		drag(node, [190, 170], 20, false);
		// Home redrew: a new card for the same key, mid-swipe.
		const redrawn = card();
		const redrawnDismiss = vi.fn();
		bindSwipeDismiss(redrawn, { key, dismiss: redrawnDismiss });
		expect(redrawn.style.transform).toBe("translateX(-30px)");
		// The finger is still on the first card, which keeps its touch.
		touch(node, "touchmove", [{ x: 60, y: 20 }], 48);
		expect(redrawn.style.transform).toBe("translateX(-140px)");
		touch(node, "touchend", [], 150);
		expect(redrawn.hasAttribute("data-leaving")).toBe(true);
		// A redraw while it leaves draws it gone.
		const again = card();
		bindSwipeDismiss(again, { key, dismiss: vi.fn() });
		expect(again.hidden).toBe(true);
		await vi.advanceTimersByTimeAsync(200);
		expect(dismiss).toHaveBeenCalledTimes(1);
		expect(redrawnDismiss).not.toHaveBeenCalled();
		// Gone: the next draw of that key is a card at rest.
		const later = card();
		bindSwipeDismiss(later, { key, dismiss: vi.fn() });
		expect(later.hidden).toBe(false);
		expect(later.style.transform).toBe("");
	});
});
