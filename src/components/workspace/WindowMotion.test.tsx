// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ActivityDot } from "@/components/agents/StatusBits";
import { DureLoader } from "@/components/ui/dure-loader";
import { StatusDot } from "@/components/ui/status-dot";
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
		<StatusDot tone="run" pulse />
	</>
);
/** What in the page moves without end. */
const moving = (page: Element) =>
	[
		...page.querySelectorAll(
			'[data-agent-motion="breathe"], [data-agent-motion="pulse"], .chat-shimmer-light, .dure-loader:not([data-still]), .animate-pulse',
		),
	].length;

describe("WindowMotion", () => {
	it("rests everything that moves without end while the window is not in front", () => {
		const { container } = render(
			<WindowMotion>{everythingThatMoves}</WindowMotion>,
		);
		expect(moving(container)).toBe(5);
		bringToFront(false);
		expect(moving(container)).toBe(0);
		// The state still reads: colour, words and the loader's mark stay.
		expect(
			container.querySelectorAll('.agent-status-dot[data-agent-tone="live"]'),
		).not.toHaveLength(0);
		expect(container.querySelector(".chat-shimmer")?.textContent).toBe(
			"Responding…",
		);
		expect(container.querySelector(".dure-loader")).not.toBeNull();
		bringToFront(true);
		expect(moving(container)).toBe(5);
	});

	it("brings a mark back into the breath all marks share", () => {
		const now = vi.spyOn(performance, "now").mockReturnValue(1_000);
		const { container } = render(
			<WindowMotion>
				<ActivityDot activity="working" />
			</WindowMotion>,
		);
		const delay = () =>
			container
				.querySelector<HTMLElement>(".agent-status-dot")
				?.style.getPropertyValue("--agent-status-breath-delay");
		expect(delay()).toBe("-1000ms");
		bringToFront(false);
		now.mockReturnValue(3_800);
		bringToFront(true);
		expect(delay()).toBe("-1000ms");
		bringToFront(false);
		now.mockReturnValue(4_000);
		bringToFront(true);
		expect(delay()).toBe("-1200ms");
	});

	it("draws again only what moves", () => {
		const drawn = vi.fn();
		const Still = () => {
			drawn();
			return null;
		};
		render(
			<WindowMotion>
				<Still />
			</WindowMotion>,
		);
		drawn.mockClear();
		bringToFront(false);
		expect(drawn).not.toHaveBeenCalled();
	});
});
