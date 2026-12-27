import { describe, expect, it, vi } from "vitest";
import { HOLD_MS, HOLD_SLOP } from "./holdDrag";
import { SWIPE_OPEN_PX, swipeIntent, swipeOpens, swipeOpensList } from "./swipeToList";

/** A touch event of one finger at (`x`, `y`), `at` ms into the gesture. */
function touch(target: EventTarget, type: string, x: number, y: number, at: number): void {
	const event = new Event(type, { bubbles: true });
	const point = [{ clientX: x, clientY: y }];
	Object.defineProperties(event, {
		touches: { value: type === "touchend" ? [] : point },
		changedTouches: { value: point },
		timeStamp: { value: at },
	});
	target.dispatchEvent(event);
}

/** A drag from (`x`, 100) that ends `dx` right and `dy` down after `ms`. */
function drag(target: EventTarget, dx: number, dy: number, ms: number, x = 20): void {
	touch(target, "touchstart", x, 100, 0);
	touch(target, "touchmove", x + dx / 2, 100 + dy / 2, ms / 2);
	touch(target, "touchmove", x + dx, 100 + dy, ms);
	touch(target, "touchend", x + dx, 100 + dy, ms);
}

function page() {
	const surface = document.createElement("section");
	const inner = document.createElement("p");
	surface.append(inner);
	document.body.replaceChildren(surface);
	const open = vi.fn();
	swipeOpensList(surface, open);
	return { surface, inner, open };
}

describe("swipeIntent and swipeOpens", () => {
	it("waits for the hold's slop, then calls only a clearly rightward drag a swipe", () => {
		expect(swipeIntent(HOLD_SLOP, 2, 50)).toBe("undecided");
		expect(swipeIntent(30, 10, 50)).toBe("swipe");
		expect(swipeIntent(30, 20, 50)).toBe("other");
		expect(swipeIntent(-30, 0, 50)).toBe("other");
	});

	it("leaves a finger that rested as long as a hold to the hold", () => {
		expect(swipeIntent(2, 0, HOLD_MS)).toBe("other");
		expect(swipeIntent(30, 0, HOLD_MS)).toBe("other");
	});

	it("opens past its distance, or on a flick", () => {
		expect(swipeOpens(SWIPE_OPEN_PX, 1000)).toBe(true);
		expect(swipeOpens(SWIPE_OPEN_PX - 1, 1000)).toBe(false);
		expect(swipeOpens(30, 20)).toBe(true);
		expect(swipeOpens(-80, 20)).toBe(false);
	});
});

describe("swipeOpensList", () => {
	it("opens the list on a swipe right that starts anywhere in the conversation", () => {
		const { inner, open } = page();
		drag(inner, 90, 6, 400);
		expect(open).toHaveBeenCalledOnce();
	});

	it("leaves a scroll, a short drag and a leftward one to the page", () => {
		const { inner, open } = page();
		drag(inner, 20, 140, 300);
		drag(inner, 40, 4, 400);
		drag(inner, -90, 4, 300, 200);
		expect(open).not.toHaveBeenCalled();
	});

	it("leaves a hold that then drags right to the hold, as it moves the terminal's cursor", () => {
		const { inner, open } = page();
		touch(inner, "touchstart", 20, 100, 0);
		touch(inner, "touchmove", 22, 100, HOLD_MS + 50);
		touch(inner, "touchmove", 120, 100, HOLD_MS + 200);
		touch(inner, "touchend", 120, 100, HOLD_MS + 200);
		expect(open).not.toHaveBeenCalled();
	});

	it("reads how far the finger went from its moves, as a lift may carry no position", () => {
		const { inner, open } = page();
		touch(inner, "touchstart", 20, 100, 0);
		touch(inner, "touchmove", 60, 102, 100);
		touch(inner, "touchmove", 110, 104, 200);
		const lift = new Event("touchend", { bubbles: true });
		Object.defineProperty(lift, "timeStamp", { value: 220 });
		inner.dispatchEvent(lift);
		expect(open).toHaveBeenCalledOnce();
	});

	it("leaves a drag to a field, and to a block that scrolls across and is not at its start", () => {
		const { surface, open } = page();
		const field = document.createElement("textarea");
		const code = document.createElement("pre");
		code.style.overflowX = "auto";
		let left = 40;
		Object.defineProperty(code, "scrollLeft", { get: () => left });
		surface.append(field, code);
		drag(field, 90, 0, 300);
		drag(code, 90, 0, 300);
		expect(open).not.toHaveBeenCalled();
		left = 0;
		drag(code, 90, 0, 300);
		expect(open).toHaveBeenCalledOnce();
	});

	it("adds nothing where the back leads elsewhere", () => {
		const surface = document.createElement("section");
		const listen = vi.spyOn(surface, "addEventListener");
		expect(swipeOpensList(surface, undefined)).toBe(surface);
		expect(listen).not.toHaveBeenCalled();
	});
});
