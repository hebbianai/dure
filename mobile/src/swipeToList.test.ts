import { describe, expect, it, vi } from "vitest";
import { HOLD_MS, HOLD_SLOP } from "./holdDrag";
import { SWIPE_OPEN_PX, swipeIntent, swipeOpens, swipeOpensList, swipeSettles } from "./swipeToList";

/** A touch event of one finger at (`x`, `y`), `at` ms into the gesture. */
function touch(target: EventTarget, type: string, x: number, y: number, at: number): Event {
	const event = new Event(type, { bubbles: true, cancelable: true });
	const point = [{ clientX: x, clientY: y }];
	Object.defineProperties(event, {
		touches: { value: type === "touchend" ? [] : point },
		changedTouches: { value: point },
		timeStamp: { value: at },
	});
	target.dispatchEvent(event);
	return event;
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

	it("decides from distance and the release velocity toward or away from the destination", () => {
		expect(swipeSettles(40, 0.1)).toBe(false);
		expect(swipeSettles(40, 0.8)).toBe(true);
		expect(swipeSettles(105, 0)).toBe(true);
		expect(swipeSettles(105, -0.8)).toBe(false);
		expect(swipeSettles(0, 1)).toBe(false);
	});

	it("locks only after slop, prevents drift on reversal and ignores a flick followed by a pause", () => {
		const { inner, open } = page();
		touch(inner, "touchstart", 20, 100, 0);
		expect(touch(inner, "touchmove", 25, 100, 10).defaultPrevented).toBe(false);
		expect(touch(inner, "touchmove", 140, 100, 100).defaultPrevented).toBe(true);
		expect(touch(inner, "touchmove", 50, 150, 140).defaultPrevented).toBe(true);
		touch(inner, "touchend", 50, 150, 150);
		touch(inner, "touchstart", 20, 100, 0);
		touch(inner, "touchmove", 60, 100, 30);
		touch(inner, "touchend", 60, 100, 250);
		expect(open).not.toHaveBeenCalled();
	});

	it("takes a late flick after a slow start, but yields permanently to a vertical or leftward start", () => {
		const { inner, open } = page();
		for (const [x, y] of [[24, 130], [0, 100]]) {
			touch(inner, "touchstart", 20, 100, 0);
			expect(touch(inner, "touchmove", x, y, 60).defaultPrevented).toBe(false);
			expect(touch(inner, "touchmove", 150, 100, 150).defaultPrevented).toBe(false);
			touch(inner, "touchend", 150, 100, 160);
		}
		expect(open).not.toHaveBeenCalled();
		touch(inner, "touchstart", 20, 100, 0);
		touch(inner, "touchmove", 35, 100, 250);
		touch(inner, "touchmove", 75, 100, 280);
		touch(inner, "touchend", 75, 100, 290);
		expect(open).toHaveBeenCalledOnce();
	});

	it("leaves text selection, editing, controls and overlays alone", () => {
		const { surface, inner, open } = page();
		inner.textContent = "Select me";
		const selection = document.getSelection()!;
		selection.selectAllChildren(inner);
		drag(inner, 100, 0, 300);
		selection.removeAllRanges();
		for (const markup of ['<input>', '<b contenteditable></b>', '<div class="tray"></div>',
			'<div class="dpad"></div>', '<div class="sheet"></div>', '<div class="image-viewer"></div>',
			'<div role="dialog"></div>', '<div aria-modal="true"></div>']) {
			surface.innerHTML = markup;
			drag(surface.firstChild!, 100, 0, 300);
		}
		expect(open).not.toHaveBeenCalled();
	});

	it("adds nothing where the back leads elsewhere", () => {
		const surface = document.createElement("section");
		const listen = vi.spyOn(surface, "addEventListener");
		expect(swipeOpensList(surface, undefined)).toBe(surface);
		expect(listen).not.toHaveBeenCalled();
	});
});
