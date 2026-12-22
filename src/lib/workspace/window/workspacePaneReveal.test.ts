import { describe, expect, it, vi } from "vitest";
import {
	revealPaneInOwningWindow,
	type WorkspacePaneRevealTransport,
	type WorkspacePaneRevealWindow,
} from "./workspacePaneReveal";

function fakeWindow(label: string): WorkspacePaneRevealWindow {
	return {
		label,
		show: vi.fn(async () => {}),
		unminimize: vi.fn(async () => {}),
		setFocus: vi.fn(async () => {}),
	};
}

function makeTransport(
	overrides: Partial<WorkspacePaneRevealTransport> = {},
): WorkspacePaneRevealTransport {
	return {
		currentWindowLabel: () => "main",
		getSpaces: () => [
			{ id: "space-main" },
			{ id: "space-popout", kind: "popout" },
		],
		navigateLocally: vi.fn(),
		resolveMountedWindowLabel: vi.fn(async () => undefined),
		getWindowByLabel: vi.fn(async () => null),
		getAllWindows: vi.fn(async () => []),
		emitReveal: vi.fn(async () => {}),
		bringWindowForward: vi.fn(async () => {}),
		...overrides,
	};
}

describe("revealPaneInOwningWindow", () => {
	it("navigates locally when the current window can present the target Space", async () => {
		const transport = makeTransport({ currentWindowLabel: () => "main" });
		const revealed = await revealPaneInOwningWindow(
			"space-main",
			"pane-1",
			transport,
		);
		expect(revealed).toBe(true);
		expect(transport.navigateLocally).toHaveBeenCalledWith(
			"space-main",
			"pane-1",
		);
		expect(transport.emitReveal).not.toHaveBeenCalled();
	});

	it("routes a normal Space reveal from a popout window to the window owning that Space and focuses it", async () => {
		const mainWindow = fakeWindow("main");
		const transport = makeTransport({
			currentWindowLabel: () => "win-popout-space-popout",
			resolveMountedWindowLabel: vi.fn(async () => "main"),
			getWindowByLabel: vi.fn(async (label) =>
				label === "main" ? mainWindow : null,
			),
		});

		const revealed = await revealPaneInOwningWindow(
			"space-main",
			"pane-1",
			transport,
		);
		expect(revealed).toBe(true);
		expect(transport.navigateLocally).not.toHaveBeenCalled();
		expect(transport.emitReveal).toHaveBeenCalledWith("main", {
			desktopId: "space-main",
			panelId: "pane-1",
		});
		expect(transport.bringWindowForward).toHaveBeenCalledWith(mainWindow);
	});

	it("falls back to an open torn-out full window when main is closed", async () => {
		const tornOut = fakeWindow("win-1751234567890-0");
		const transport = makeTransport({
			currentWindowLabel: () => "win-popout-space-popout",
			getAllWindows: vi.fn(async () => [
				fakeWindow("win-popout-space-popout"),
				tornOut,
			]),
		});

		const revealed = await revealPaneInOwningWindow(
			"space-main",
			"pane-1",
			transport,
		);
		expect(revealed).toBe(true);
		expect(transport.emitReveal).toHaveBeenCalledWith("win-1751234567890-0", {
			desktopId: "space-main",
			panelId: "pane-1",
		});
		expect(transport.bringWindowForward).toHaveBeenCalledWith(tornOut);
	});

	it("routes a popout Space reveal from a full window to that popout window", async () => {
		const popoutWindow = fakeWindow("win-popout-space-popout");
		const transport = makeTransport({
			currentWindowLabel: () => "main",
			getWindowByLabel: vi.fn(async (label) =>
				label === "win-popout-space-popout" ? popoutWindow : null,
			),
		});

		const revealed = await revealPaneInOwningWindow(
			"space-popout",
			"pane-2",
			transport,
		);
		expect(revealed).toBe(true);
		expect(transport.navigateLocally).not.toHaveBeenCalled();
		expect(transport.emitReveal).toHaveBeenCalledWith(
			"win-popout-space-popout",
			{
				desktopId: "space-popout",
				panelId: "pane-2",
			},
		);
		expect(transport.bringWindowForward).toHaveBeenCalledWith(popoutWindow);
	});

	it("returns false when no open window can present the target Space", async () => {
		const transport = makeTransport({
			currentWindowLabel: () => "win-popout-space-popout",
			getAllWindows: vi.fn(async () => [
				fakeWindow("win-popout-space-popout"),
			]),
		});

		const revealed = await revealPaneInOwningWindow(
			"space-main",
			"pane-1",
			transport,
		);
		expect(revealed).toBe(false);
		expect(transport.navigateLocally).not.toHaveBeenCalled();
		expect(transport.emitReveal).not.toHaveBeenCalled();
	});
});
