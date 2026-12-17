// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClampedText } from "@/components/ui/clamped-text";

/** jsdom lays nothing out: a text holds `held` px and shows `shown`, down and
 *  across. */
function measured(held: number, shown: number) {
	for (const [whole, seen] of [
		["scrollHeight", "clientHeight"],
		["scrollWidth", "clientWidth"],
	] as const) {
		vi.spyOn(HTMLElement.prototype, whole, "get").mockReturnValue(held);
		vi.spyOn(HTMLElement.prototype, seen, "get").mockReturnValue(shown);
	}
}

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

const WORDS = ["ops@gpu-1.internal:22", "via", "ProxyJump", "bastion", "→ second"];

function shownText(): HTMLElement {
	const text = document.querySelector<HTMLElement>('[data-slot="clamped-text"]');
	if (!text) throw new Error("the clamped text is missing");
	return text;
}

describe("ClampedText", () => {
	it("wraps its words to its lines, breaking only between them", () => {
		measured(30, 30);
		render(<ClampedText words={WORDS} lines={2} className="text-meta" />);
		const text = shownText();
		expect(text.className).toContain("line-clamp-2");
		expect(text.textContent).toBe(WORDS.join(" "));
		// Each word is kept whole; the spaces between them are where lines break.
		const kept = [...text.querySelectorAll(".whitespace-nowrap")].map((word) => word.textContent);
		expect(kept).toEqual(WORDS);
		// All of it shows, so it is no tooltip.
		expect(text.hasAttribute("data-state")).toBe(false);
	});

	it("shows all of it in the shared tooltip once it is cut", () => {
		measured(45, 30);
		render(<ClampedText words={WORDS} lines={2} />);
		// Radix marks its trigger with the tooltip's state.
		expect(shownText().getAttribute("data-state")).toBe("closed");
	});
});
