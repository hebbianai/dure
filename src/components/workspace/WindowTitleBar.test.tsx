// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
	SidebarTitleBar,
	WorkspaceTitleBar,
} from "@/components/workspace/WindowTitleBar";
import { setLang, t } from "@/lib/i18n";
import { onOpenNativeSearch } from "@/lib/search/nativeSearchBus";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { focusByKeyboard } from "@/test/keyboardFocus";

vi.mock("@/components/agents/NextUpChip", () => ({
	NextUpChip: () => null,
}));
vi.mock("@/components/design/PinpointLauncher", () => ({
	PinpointLauncher: () => null,
}));
vi.mock("@/components/workspace/BackendNoticeChips", () => ({
	BackendNoticeChips: () => null,
}));

const initialSidebar = useWindowSidebarStore.getState();

describe("WindowTitleBar Command Palette trigger and shortcut tooltips", () => {
	beforeEach(() => {
		setLang("en");
		setDesktopPlatform("linux");
		useStore.setState({ shortcutOverrides: {} });
		useWindowSidebarStore.setState({ ...initialSidebar, open: true }, true);
	});

	afterEach(() => {
		cleanup();
		setDesktopPlatform("linux");
		useStore.setState({ shortcutOverrides: {} });
		useWindowSidebarStore.setState(initialSidebar, true);
	});

	it("opens the Command Palette from WorkspaceTitleBar and shows the dynamic platform shortcut tooltip", () => {
		const opened = vi.fn();
		const stop = onOpenNativeSearch(opened);
		try {
			const view = render(
				<TooltipProvider>
					<WorkspaceTitleBar />
				</TooltipProvider>,
			);

			const button = screen.getByRole("button", {
				name: t("common.unifiedSearch"),
			});
			expect(button.getAttribute("aria-label")).toBe("Command Palette");
			focusByKeyboard(button);
			expect(screen.getByRole("tooltip").textContent).toBe(
				"Command Palette (Ctrl+P)",
			);

			fireEvent.click(button);
			expect(opened).toHaveBeenCalledExactlyOnceWith("");
			view.unmount();

			setDesktopPlatform("macos");
			useStore.setState({
				shortcutOverrides: {
					"native-search": { mod: true, shift: true, alt: false, key: "p" },
				},
			});
			render(
				<TooltipProvider>
					<WorkspaceTitleBar />
				</TooltipProvider>,
			);
			const macButton = screen.getByRole("button", {
				name: t("common.unifiedSearch"),
			});
			focusByKeyboard(macButton);
			expect(screen.getByRole("tooltip").textContent).toBe(
				"Command Palette (⌘⇧P)",
			);
		} finally {
			stop();
		}
	});

	it("adds dynamic shortcut hints to SidebarTitleBar and PaneHistoryNav tooltips while preserving accessible names", () => {
		setDesktopPlatform("macos");
		const view = render(
			<TooltipProvider>
				<SidebarTitleBar />
			</TooltipProvider>,
		);

		const toggleBtn = screen.getByRole("button", {
			name: t("workspace.titleBar.collapseSidebar"),
		});
		focusByKeyboard(toggleBtn);
		expect(screen.getByRole("tooltip").textContent).toBe(
			`${t("workspace.titleBar.collapseSidebar")} (⌘S)`,
		);

		const backBtn = screen.getByRole("button", {
			name: t("workspace.titleBar.historyBack"),
		});
		const forwardBtn = screen.getByRole("button", {
			name: t("workspace.titleBar.historyForward"),
		});
		focusByKeyboard(backBtn);
		expect(screen.getByRole("tooltip").textContent).toBe(
			`${t("workspace.titleBar.historyBack")} (⌘[)`,
		);
		focusByKeyboard(forwardBtn);
		expect(screen.getByRole("tooltip").textContent).toBe(
			`${t("workspace.titleBar.historyForward")} (⌘])`,
		);

		view.unmount();
		setDesktopPlatform("windows");
		render(
			<TooltipProvider>
				<SidebarTitleBar />
			</TooltipProvider>,
		);
		const winToggleBtn = screen.getByRole("button", {
			name: t("workspace.titleBar.collapseSidebar"),
		});
		focusByKeyboard(winToggleBtn);
		expect(screen.getByRole("tooltip").textContent).toBe(
			`${t("workspace.titleBar.collapseSidebar")} (Ctrl+S)`,
		);
	});
});
