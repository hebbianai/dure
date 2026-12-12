import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRequestPresses, NEW_CARD_HOLD_MS } from "./requestPress";

describe("presses on request cards", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => {
		vi.useRealTimers();
		document.body.replaceChildren();
	});

	const answered: string[] = [];
	const presses = () => {
		answered.length = 0;
		const place = createRequestPresses();
		/** Draws a card with one button for each request, as home does. */
		return (...keys: string[]) => {
			place.place(keys);
			const buttons = keys.map((key) => {
				const button = document.createElement("button");
				place.wire(button, key, false, () => answered.push(key));
				return button;
			});
			document.body.replaceChildren(...buttons);
			return buttons;
		};
	};
	const down = (button: HTMLElement) =>
		button.dispatchEvent(new Event("pointerdown", { bubbles: true }));
	const up = (button: HTMLElement) =>
		button.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
	const press = (button: HTMLElement) => {
		down(button);
		up(button);
	};

	it("answers a card that stood a while, also once it is drawn anew", () => {
		const draw = presses();
		draw("a");
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		const [again] = draw("a");
		expect(again.disabled).toBe(false);
		press(again);
		expect(answered).toEqual(["a"]);
	});

	it("keeps a new card and one that may have moved off for a moment", () => {
		const draw = presses();
		const [first] = draw("a");
		expect(first.disabled).toBe(true);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		expect(first.disabled).toBe(false);

		// The second press of a double press, on the card that came up.
		draw("a", "b");
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		const [moved] = draw("b");
		expect(moved.disabled).toBe(true);
		press(moved);
		moved.disabled = false;
		press(moved);
		expect(answered).toEqual([]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		press(moved);
		expect(answered).toEqual(["b"]);
	});

	it("does not count a press that began on another card", () => {
		const draw = presses();
		const [first] = draw("a");
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		down(first);
		const [second] = draw("b");
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		up(second);
		expect(answered).toEqual([]);
		press(second);
		expect(answered).toEqual(["b"]);
	});

	it("takes a key or assistive technology, and a held key once", () => {
		const draw = presses();
		const [button] = draw("a");
		button.click();
		expect(answered).toEqual([]);
		vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		button.click();
		expect(answered).toEqual(["a"]);
		const key = (repeat: boolean) =>
			button.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Enter", repeat, cancelable: true }),
			);
		expect(key(false)).toBe(true);
		expect(key(true)).toBe(false);
	});
});
