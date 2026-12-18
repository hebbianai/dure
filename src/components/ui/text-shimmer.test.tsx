// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ShimmerMoves, TextShimmer } from "@/components/ui/text-shimmer";

const css = readFileSync("src/index.css", "utf8");

function keyframes(name: string): string {
	const body = css.match(
		new RegExp(`@keyframes ${name} \\{((?:[^{}]|\\{[^{}]*\\})*)\\}`),
	)?.[1];
	if (body === undefined) throw new Error(`no @keyframes ${name}`);
	return body;
}
const animatedProperties = (name: string) => [
	...new Set(
		[...keyframes(name).matchAll(/([a-z-]+)\s*:/g)].map(([, property]) => property),
	),
];
const travel = (name: string) =>
	[...keyframes(name).matchAll(/translateX\((-?[\d.]+)%\)/g)].map(
		([, percent]) => Number(percent),
	);
/** How the named animation runs: what its `animation` declaration says after the name. */
const timing = (name: string) =>
	css.match(new RegExp(`animation: ${name} ([^;]+);`))?.[1];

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

	it("stays a live line without light where nobody looks", () => {
		const line = (moves: boolean) => (
			<ShimmerMoves value={moves}>
				<TextShimmer>Working</TextShimmer>
			</ShimmerMoves>
		);
		const { container, rerender } = render(line(false));
		expect(container.innerHTML).toBe('<span class="chat-shimmer">Working</span>');
		rerender(line(true));
		expect(container.querySelector(".chat-shimmer-light")).not.toBeNull();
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

	it("keeps the copy on the text: the window's move and the copy's cancel out", () => {
		const there = travel("chat-shimmer-window");
		expect(there).toHaveLength(2);
		expect(travel("chat-shimmer-copy")).toEqual(there.map((x) => -x));
		expect(timing("chat-shimmer-window")).toBe("2.4s linear infinite");
		expect(timing("chat-shimmer-copy")).toBe(timing("chat-shimmer-window"));
	});

	it("rests where nobody sees it: a hidden Space, reduced motion", () => {
		const paused = css.match(
			/([^{}]+)\{\s*animation-play-state: paused;\s*\}/,
		)?.[1];
		const hidden = '[role="tabpanel"][aria-hidden="true"]';
		expect(paused).toContain(`${hidden} .chat-shimmer-light,`);
		expect(paused).toContain(`${hidden} .chat-shimmer-light > span,`);
		expect(css).toMatch(
			/@media \(prefers-reduced-motion: reduce\) \{\s*\.chat-shimmer-light \{\s*display: none;\s*\}\s*\}/,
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
