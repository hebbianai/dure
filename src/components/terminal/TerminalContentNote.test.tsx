// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	endTerminalContent,
	observeTerminalContent,
} from "@/lib/terminal/presentation/terminalContentNote";
import { hmuxPaneBinding } from "@/test/terminalRecordFixtures";
import { DockedSessionMessage, SessionRegion } from "./SessionRegion";
import { VisibilityRetainedStructuredTerminal } from "./VisibilityRetainedStructuredTerminal";

vi.mock("@/components/terminal/structured/StructuredTerminalView", () => ({
	StructuredTerminalView: () => <p>terminal</p>,
}));

const SURFACE = "session-a";
const note = () => screen.queryByText(t("terminal.chrome.contentReduced"));
const grid = () => screen.getByTestId("terminal-grid-box");
/** Frames of one kind, ten a second, for `ms`. */
const frames = (reduced: boolean, ms = 100, epoch = "terminal-a") =>
	act(() => {
		for (let at = 0; at < ms; at += 100) {
			observeTerminalContent(SURFACE, epoch, reduced);
			vi.advanceTimersByTime(100);
		}
	});

function pane(message = false) {
	return (
		<SessionRegion>
			<VisibilityRetainedStructuredTerminal
				sessionId={SURFACE}
				kind="pty"
				binding={hmuxPaneBinding(SURFACE)}
			/>
			{message && <DockedSessionMessage>the agent stopped</DockedSessionMessage>}
		</SessionRegion>
	);
}

let view: ReturnType<typeof render>;
beforeEach(() => {
	vi.useFakeTimers();
	view = render(pane());
});
afterEach(() => {
	act(() => endTerminalContent(SURFACE));
	cleanup();
	vi.useRealTimers();
});

it("says that colors and links are missing while they are", () => {
	frames(true, 900);
	expect(note()).toBeNull();
	frames(true, 200);
	expect(note()).not.toBeNull();
	frames(false, 2_900);
	expect(note()).not.toBeNull();
	frames(false, 200);
	expect(note()).toBeNull();
});

it("keeps to the last frame when the screen then stands still", () => {
	frames(true);
	act(() => vi.advanceTimersByTime(60_000));
	expect(note()).not.toBeNull();
	frames(false);
	act(() => vi.advanceTimersByTime(60_000));
	expect(note()).toBeNull();
});

it("doesn't flash for a screen that changes back and forth", () => {
	for (let n = 0; n < 40; n += 1) {
		frames(true, 200);
		frames(false, 200);
		expect(note()).toBeNull();
	}
	frames(true, 1_100);
	expect(note()).not.toBeNull();
	for (let n = 0; n < 40; n += 1) {
		frames(false, 200);
		frames(true, 200);
		expect(note()).not.toBeNull();
	}
});

it("stays closed until the state comes back", () => {
	frames(true, 1_100);
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(note()).toBeNull();
	frames(false, 1_000);
	frames(true, 5_000);
	expect(note()).toBeNull();
	frames(false, 3_100);
	frames(true, 1_100);
	expect(note()).not.toBeNull();
});

it("starts over with another terminal in the same pane", () => {
	frames(true, 1_100);
	frames(false, 100, "terminal-b");
	expect(note()).toBeNull();
	frames(true, 1_100, "terminal-b");
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	frames(true, 900, "terminal-c");
	expect(note()).toBeNull();
	frames(true, 200, "terminal-c");
	expect(note()).not.toBeNull();
});

it("goes with the terminal, also before it was shown", () => {
	frames(true, 1_100);
	act(() => endTerminalContent(SURFACE));
	expect(note()).toBeNull();
	frames(true, 500);
	act(() => {
		endTerminalContent(SURFACE);
		vi.advanceTimersByTime(60_000);
	});
	expect(note()).toBeNull();
});

it("stays closed when the view is lost and comes back", () => {
	frames(true, 1_100);
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	act(() => endTerminalContent(SURFACE));
	frames(true, 5_000);
	expect(note()).toBeNull();
	frames(false, 3_100);
	frames(true, 1_100);
	expect(note()).not.toBeNull();
});

it("gives way to a message about the session", () => {
	frames(true, 1_100);
	view.rerender(pane(true));
	expect(note()).toBeNull();
	expect(screen.getByText("the agent stopped")).not.toBeNull();
	view.rerender(pane());
	expect(note()).not.toBeNull();
});

it("lets the terminal follow a pane that gets smaller", () => {
	vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
		new DOMRect(0, 0, 800, 400),
	);
	frames(true, 1_100);
	expect(note()).not.toBeNull();
	expect(grid().style.minHeight).toBe("");
	view.rerender(pane(true));
	expect(grid().style.minHeight).toBe("400px");
	vi.restoreAllMocks();
});
