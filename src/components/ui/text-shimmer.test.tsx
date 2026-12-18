// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TextShimmer } from "@/components/ui/text-shimmer";

const css = readFileSync("src/index.css", "utf8");

/** Every property the named keyframes move. */
function animatedProperties(name: string): string[] {
	const body = css.match(
		new RegExp(`@keyframes ${name} \\{((?:[^{}]|\\{[^{}]*\\})*)\\}`),
	)?.[1];
	if (body === undefined) throw new Error(`no @keyframes ${name}`);
	return [
		...new Set(
			[...body.matchAll(/([a-z-]+)\s*:/g)].map(([, property]) => property ?? ""),
		),
	];
}

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("TextShimmer", () => {
	it("says its text once, to a reader and to assistive technology", () => {
		render(
			<TextShimmer role="status" className="truncate">
				Working
			</TextShimmer>,
		);
		const line = screen.getByRole("status");
		expect(line.textContent).toBe("Working");
		expect(line.className).toBe("chat-shimmer truncate");

		// The light is a copy that only draws the text.
		const light = line.querySelector(".chat-shimmer-light");
		expect(light?.getAttribute("aria-hidden")).toBe("true");
		expect(light?.firstElementChild?.getAttribute("data-text")).toBe("Working");
	});

	it("keeps the light on the text it shows when the text changes", () => {
		const { container, rerender } = render(<TextShimmer>Read a.ts</TextShimmer>);
		const light = container.querySelector(".chat-shimmer-light");
		rerender(<TextShimmer>Read b.ts</TextShimmer>);
		// The same element, so the sweep goes on instead of starting over.
		expect(container.querySelector(".chat-shimmer-light")).toBe(light);
		expect(light?.firstElementChild?.getAttribute("data-text")).toBe("Read b.ts");
	});

	it("leaves plain text behind when the work ends", () => {
		const text = (active: boolean) => (
			<TextShimmer active={active} className="truncate">
				Ran 3 commands
			</TextShimmer>
		);
		const { container, rerender } = render(text(true));
		rerender(text(false));
		expect(container.innerHTML).toBe(
			'<span class="truncate">Ran 3 commands</span>',
		);
	});

	// An animation of anything else needs the main thread, and then wakes every
	// status dot of the window each time it moves (#1599).
	it("moves by transform alone, without a timer", () => {
		expect(animatedProperties("chat-shimmer-window")).toEqual(["transform"]);
		expect(animatedProperties("chat-shimmer-copy")).toEqual(["transform"]);

		vi.useFakeTimers();
		render(<TextShimmer>Working</TextShimmer>);
		expect(vi.getTimerCount()).toBe(0);
	});
});
