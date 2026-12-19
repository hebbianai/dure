// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SessionRegion } from "./SessionRegion";
import { VisibilityRetainedStructuredTerminal } from "./VisibilityRetainedStructuredTerminal";
import { t } from "@/lib/i18n";
import { hmuxPaneBinding } from "@/test/terminalRecordFixtures";
import { observeTerminalContent } from "@/lib/terminal/presentation/terminalContentNote";

vi.mock("@/components/terminal/structured/StructuredTerminalView", () => ({
	StructuredTerminalView: () => <p>terminal</p>,
}));

const SURFACE = "session-a";
const note = () => screen.queryByText(t("terminal.chrome.contentReduced"));
/** Frames of one kind, ten a second, for `ms`. */
const frames = (reduced: boolean, ms = 100) =>
	act(() => {
		for (let at = 0; at < ms; at += 100) {
			observeTerminalContent(SURFACE, reduced);
			vi.advanceTimersByTime(100);
		}
	});

beforeEach(() => {
	vi.useFakeTimers();
	render(
		<SessionRegion>
			<VisibilityRetainedStructuredTerminal
				sessionId={SURFACE}
				kind="pty"
				binding={hmuxPaneBinding(SURFACE)}
			/>
		</SessionRegion>,
	);
});
afterEach(() => {
	frames(false, 4_000);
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

it("keeps saying it when the screen then stands still", () => {
	frames(true);
	act(() => vi.advanceTimersByTime(60_000));
	expect(note()).not.toBeNull();
});

it("doesn't flash for a screen that changes back and forth", () => {
	for (let n = 0; n < 40; n += 1) {
		frames(true, 200);
		frames(false, 200);
		expect(note()).toBeNull();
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
