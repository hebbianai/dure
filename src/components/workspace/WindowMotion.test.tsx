// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ActivityDot } from "@/components/agents/StatusBits";
import { DureLoader } from "@/components/ui/dure-loader";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { WindowMotion } from "./WindowMotion";

const focus = vi.hoisted(() => ({
	inFront: true,
	listeners: new Set<(focused: boolean) => void>(),
}));
vi.mock("@/lib/workspace/window/currentWindowFocus", () => ({
	currentWindowIsFocused: () => focus.inFront,
	subscribeCurrentWindowFocus: (listener: (focused: boolean) => void) => {
		focus.listeners.add(listener);
		listener(focus.inFront);
		return () => focus.listeners.delete(listener);
	},
}));
const bringToFront = (inFront: boolean) =>
	act(() => {
		focus.inFront = inFront;
		for (const listener of focus.listeners) listener(inFront);
	});

beforeEach(() => {
	focus.inFront = true;
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

const everythingThatMoves = (
	<>
		<ActivityDot activity="working" />
		<ActivityDot activity="connecting" />
		<TextShimmer>Responding…</TextShimmer>
		<DureLoader />
	</>
);
/** What in the page moves without end. */
const moving = (page: Element) =>
	[
		...page.querySelectorAll(
			'[data-agent-motion="breathe"], [data-agent-motion="pulse"], .chat-shimmer-light, .dure-loader:not([data-still])',
		),
	].length;

const Still = ({ drawn }: { drawn: () => void }) => {
	drawn();
	return null;
};

describe("WindowMotion", () => {
	it("rests everything that moves without end while the window is not in front", () => {
		const { container } = render(
			<WindowMotion>{everythingThatMoves}</WindowMotion>,
		);
		expect(moving(container)).toBe(4);
		bringToFront(false);
		expect(moving(container)).toBe(0);
		// The state still reads: working keeps its colour and its ring, and the
		// words and the loader's mark stay.
		expect(
			container.querySelectorAll(
				'.agent-status-dot[data-agent-tone="live"][data-agent-motion="held"]',
			),
		).toHaveLength(1);
		expect(container.querySelector(".chat-shimmer")?.textContent).toBe(
			"Responding…",
		);
		expect(container.querySelector(".dure-loader")).not.toBeNull();
		bringToFront(true);
		expect(moving(container)).toBe(4);
	});

	it("breathes on from the held ring, and later marks join that breath", () => {
		const now = vi.spyOn(performance, "now").mockReturnValue(1_000);
		const page = (marks: string[]) => (
			<WindowMotion>
				{marks.map((mark) => (
					<ActivityDot key={mark} activity="working" />
				))}
			</WindowMotion>
		);
		const { container, rerender } = render(page(["a", "b"]));
		/** How far into a breath each mark started, in milliseconds. */
		const starts = () =>
			[...container.querySelectorAll<HTMLElement>(".agent-status-dot")].map(
				(mark) =>
					Math.abs(
						Number.parseInt(
							mark.style.getPropertyValue("--agent-status-breath-delay"),
							10,
						),
					),
			);
		bringToFront(false);
		now.mockReturnValue(5_000);
		bringToFront(true);
		// A breath begins where the ring was held: no jump.
		expect(starts()).toEqual([0, 0]);
		now.mockReturnValue(5_700);
		rerender(page(["a", "b", "c"]));
		expect(starts()).toEqual([0, 0, 700]);
	});

	it("draws again only what moves", () => {
		const drawn = vi.fn();
		render(
			<WindowMotion>
				<Still drawn={drawn} />
			</WindowMotion>,
		);
		drawn.mockClear();
		bringToFront(false);
		expect(drawn).not.toHaveBeenCalled();
	});
});
