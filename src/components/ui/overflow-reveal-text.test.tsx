// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	OVERFLOW_REVEAL_DELAY_MS,
	OverflowRevealText,
} from "@/components/ui/overflow-reveal-text";

function renderMeasuredText(
	text: string,
	{
		viewportWidth,
		contentWidth,
	}: { viewportWidth: number; contentWidth: number },
) {
	render(<OverflowRevealText text={text} className="flex-1" />);
	const content = screen.getByText(text);
	const viewport = content.parentElement;
	if (!viewport) throw new Error("overflow text viewport is missing");
	Object.defineProperty(viewport, "clientWidth", {
		configurable: true,
		value: viewportWidth,
	});
	Object.defineProperty(content, "scrollWidth", {
		configurable: true,
		value: contentWidth,
	});
	return { content, viewport };
}

afterEach(() => {
	cleanup();
	vi.clearAllTimers();
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe("OverflowRevealText", () => {
	it("moves by the exact clipped distance only after the hover delay", () => {
		vi.useFakeTimers();
		const { content, viewport } = renderMeasuredText(
			"a deliberately long path",
			{
				viewportWidth: 100,
				contentWidth: 240,
			},
		);

		fireEvent.pointerEnter(viewport, { pointerType: "mouse" });
		act(() => vi.advanceTimersByTime(OVERFLOW_REVEAL_DELAY_MS - 1));
		expect(content.style.transform).toBe("");

		act(() => vi.advanceTimersByTime(1));
		expect(content.style.transform).toBe("translateX(-140px)");

		fireEvent.pointerLeave(viewport, { pointerType: "mouse" });
		expect(content.style.transform).toBe("");
	});

	it("keeps text still when it fits", () => {
		vi.useFakeTimers();
		const { content, viewport } = renderMeasuredText("short path", {
			viewportWidth: 100,
			contentWidth: 90,
		});

		fireEvent.pointerEnter(viewport, { pointerType: "mouse" });
		act(() => vi.advanceTimersByTime(OVERFLOW_REVEAL_DELAY_MS));
		expect(content.style.transform).toBe("");
	});

	it("does not move text when reduced motion is requested", () => {
		vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true }));
		vi.useFakeTimers();
		const { content, viewport } = renderMeasuredText(
			"a deliberately long path",
			{
				viewportWidth: 100,
				contentWidth: 240,
			},
		);

		fireEvent.pointerEnter(viewport, { pointerType: "mouse" });
		act(() => vi.advanceTimersByTime(OVERFLOW_REVEAL_DELAY_MS));
		expect(content.style.transform).toBe("");
	});

	describe("inline, between other parts of a line", () => {
		const FADE = /mask-image/;
		let resized: () => void = () => undefined;

		function renderInline(viewportWidth: number, contentWidth: number) {
			const widths = { clientWidth: viewportWidth, scrollWidth: contentWidth };
			vi.stubGlobal(
				"ResizeObserver",
				class {
					constructor(callback: () => void) {
						resized = callback;
					}
					observe() {}
					disconnect() {}
				},
			);
			for (const name of ["clientWidth", "scrollWidth"] as const)
				vi.spyOn(HTMLElement.prototype, name, "get").mockImplementation(
					() => widths[name],
				);
			render(<OverflowRevealText inline text="agent/license-audit" />);
			const content = screen.getByText("agent/license-audit");
			const viewport = content.parentElement as HTMLElement;
			return { content, viewport, widths };
		}

		afterEach(() => vi.restoreAllMocks());

		it("keeps no room behind its text and fades only while it is cut", () => {
			const { content, viewport, widths } = renderInline(100, 100);
			expect(content.className).not.toContain("pr-4");
			expect(viewport.className).not.toMatch(FADE);
			widths.clientWidth = 60;
			act(() => resized());
			expect(viewport.className).toMatch(FADE);
			widths.clientWidth = 100;
			act(() => resized());
			expect(viewport.className).not.toMatch(FADE);
		});

		it("reveals its end clear of the fade", () => {
			vi.useFakeTimers();
			const { content, viewport } = renderInline(60, 100);
			fireEvent.pointerEnter(viewport, { pointerType: "mouse" });
			act(() => vi.advanceTimersByTime(OVERFLOW_REVEAL_DELAY_MS));
			expect(content.style.transform).toBe("translateX(-56px)");
		});
	});
});
