// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	setTerminalCellLimit,
	terminalGridForHost,
} from "@/lib/terminal/geometry/terminalCellLimit";
import { hmuxPaneBinding } from "@/test/terminalRecordFixtures";
import { DockedSessionMessage, SessionRegion } from "./SessionRegion";
import { VisibilityRetainedStructuredTerminal } from "./VisibilityRetainedStructuredTerminal";

vi.mock("@/components/terminal/structured/StructuredTerminalView", () => ({
	StructuredTerminalView: () => <p>terminal</p>,
}));

const SURFACE = "session-a";
const ROW = 20;
const LARGE = { columns: 500, rows: 50 };
const SMALL = { columns: 100, rows: 50 };
const note = () => screen.queryByText(t("terminal.chrome.smallerThanPane"));
const measure = (grid: { columns: number; rows: number }) =>
	act(() => {
		terminalGridForHost(SURFACE, grid, ROW);
	});

function pane(message = false) {
	return (
		<SessionRegion>
			<VisibilityRetainedStructuredTerminal
				sessionId={SURFACE}
				kind="pty"
				binding={hmuxPaneBinding(SURFACE)}
			/>
			{message && <DockedSessionMessage>disconnected</DockedSessionMessage>}
		</SessionRegion>
	);
}

beforeEach(() => setTerminalCellLimit(SURFACE, 20_000));
afterEach(() => {
	cleanup();
	setTerminalCellLimit(SURFACE, undefined);
});

it("says that the terminal is drawn smaller, while it is", () => {
	render(pane());
	expect(note()).toBeNull();
	measure(LARGE);
	expect(note()).not.toBeNull();
	measure(SMALL);
	expect(note()).toBeNull();
});

it("stays closed until the terminal is drawn smaller the next time", () => {
	render(pane());
	measure(LARGE);
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(note()).toBeNull();
	// Another size that is too large is still the same state.
	measure({ columns: 600, rows: 50 });
	expect(note()).toBeNull();
	measure(SMALL);
	measure(LARGE);
	expect(note()).not.toBeNull();
});

it("is gone once the session is started again on a Host that shows every size", () => {
	render(pane());
	measure(LARGE);
	act(() => setTerminalCellLimit(SURFACE, undefined));
	measure(LARGE);
	expect(note()).toBeNull();
});

it("gives way to a message docked at the same edge", () => {
	const view = render(pane());
	measure(LARGE);
	view.rerender(pane(true));
	expect(note()).toBeNull();
	view.rerender(pane());
	expect(note()).not.toBeNull();
});
