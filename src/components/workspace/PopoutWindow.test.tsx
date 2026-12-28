// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DurableWindowCloseOptions } from "@/lib/workspace/window/useDurableWindowClose";
import { PopoutWindowRoot } from "./PopoutWindow";

const mocks = vi.hoisted(() => ({
	useDurableWindowClose: vi.fn(),
	closeWindow: vi.fn(async () => undefined),
	returnPopoutPanels: vi.fn(async () => true),
	popoutWindowStays: vi.fn(() => false),
	stopSavingWindowFrame: vi.fn(),
	startSavingWindowFrame: vi.fn(),
	nativeCaption: false,
	workspaceProps: undefined as
		| { desktopId: string; active: boolean; onReturnPopout?: () => void }
		| undefined,
}));

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ close: mocks.closeWindow }),
}));
vi.mock("@/store", () => {
	const state = {
		spaces: [{ id: "popout-1", name: "notes.md", kind: "popout" }],
		activeSpaceId: "popout-1",
		uiPrefs: {},
		setActiveSpace: () => undefined,
	};
	const useStore = (selector: (value: typeof state) => unknown) =>
		selector(state);
	useStore.getState = () => state;
	return { useStore };
});
vi.mock("@/components/workspace/Workspace", () => ({
	Workspace: (props: {
		desktopId: string;
		active: boolean;
		onReturnPopout?: () => void;
	}) => {
		mocks.workspaceProps = props;
		return <div data-testid="workspace" />;
	},
}));
vi.mock("@/components/workspace/PopoutResizeHandles", () => ({
	PopoutResizeHandles: () => <div data-testid="popout-resize-handles" />,
}));
vi.mock("@/components/workspace/SecondaryWindowShell", () => ({
	SecondaryWindowShell: ({ children }: { children: ReactNode }) => (
		<div>{children}</div>
	),
	useSecondaryWindowBoot: () => "en",
	windowChromeDragHandler: () => vi.fn(),
}));
vi.mock("@/components/ui/tooltip", () => ({
	Titled: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@/lib/workspace/pane/paneShortcuts", () => ({
	installPaneShortcuts: () => () => undefined,
}));
vi.mock("@/lib/workspace/window/windowShortcutHooks", () => ({
	useClosePaneShortcut: () => undefined,
	useTerminalFontShortcut: () => undefined,
}));
vi.mock("@/lib/terminal/renderer/terminalFontPreload", () => ({
	preloadTerminalFont: () => undefined,
}));
vi.mock("@/lib/workspace/desktop/desktopVisibilityLeaseRuntime", () => ({
	installDesktopVisibilityLeasePublisher: () => () => undefined,
}));
vi.mock("@/lib/workspace/window/windowShellShape", () => ({
	secondaryTitleInset: () => 82,
	shellChromeClass: () => "",
	useWindowShellShape: () => false,
	windowHasNativeCaption: () => mocks.nativeCaption,
}));
vi.mock("@/lib/workspace/window/popout", () => ({
	returnPopoutPanels: mocks.returnPopoutPanels,
	popoutWindowStays: mocks.popoutWindowStays,
}));
vi.mock("@/lib/workspace/window/windowSavedFrameRuntime", () => ({
	startSavingWindowFrame: mocks.startSavingWindowFrame,
}));
vi.mock("@/lib/workspace/window/useDurableWindowClose", () => ({
	useDurableWindowClose: mocks.useDurableWindowClose,
}));
vi.mock("@/lib/i18n", () => ({ t: (key: string) => key }));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	mocks.nativeCaption = false;
	mocks.workspaceProps = undefined;
});

/** What the window gave the close of its kind to do. */
function closing(): DurableWindowCloseOptions {
	render(<PopoutWindowRoot desktopId="popout-1" />);
	return mocks.useDurableWindowClose.mock.calls[0][0];
}

describe("PopoutWindowRoot", () => {
	it("saves its size and place while it is open", () => {
		mocks.startSavingWindowFrame.mockReturnValue(mocks.stopSavingWindowFrame);
		const { unmount } = render(<PopoutWindowRoot desktopId="popout-1" />);

		expect(mocks.startSavingWindowFrame).toHaveBeenCalledOnce();
		expect(mocks.stopSavingWindowFrame).not.toHaveBeenCalled();

		unmount();
		expect(mocks.stopSavingWindowFrame).toHaveBeenCalledOnce();
	});

	it("keeps the top drag strip and resize handles on macOS and closes on Return", () => {
		mocks.nativeCaption = false;
		closing();

		expect(screen.getByRole("banner")).toBeTruthy();
		expect(screen.getByText("notes.md")).toBeTruthy();
		expect(screen.getByTestId("popout-resize-handles")).toBeTruthy();
		expect(
			screen.getByTestId("workspace").parentElement?.hasAttribute("data-native-caption"),
		).toBe(false);
		expect(mocks.workspaceProps?.onReturnPopout).toBeUndefined();

		fireEvent.click(
			screen.getByRole("button", { name: "workspace.popout.returnAction" }),
		);

		expect(mocks.closeWindow).toHaveBeenCalledOnce();
		// The panes go back in the close, which both ways share.
		expect(mocks.returnPopoutPanels).not.toHaveBeenCalled();
	});

	it("omits the duplicate top strip and delegates Return to Workspace when the OS draws a caption", () => {
		mocks.nativeCaption = true;
		closing();

		expect(screen.queryByRole("banner")).toBeNull();
		expect(screen.queryByText("notes.md")).toBeNull();
		expect(screen.queryByTestId("popout-resize-handles")).toBeNull();
		const host = screen.getByTestId("workspace").parentElement;
		expect(host?.hasAttribute("data-native-caption")).toBe(true);
		expect(host?.style.getPropertyValue("--glass-radius-pane")).toBe("");

		expect(mocks.workspaceProps?.onReturnPopout).toBeTypeOf("function");
		mocks.workspaceProps?.onReturnPopout?.();
		expect(mocks.closeWindow).toHaveBeenCalledOnce();
		expect(mocks.returnPopoutPanels).not.toHaveBeenCalled();
	});

	it("returns its panes before it closes", async () => {
		await closing().prepare?.();

		expect(mocks.returnPopoutPanels).toHaveBeenCalledExactlyOnceWith("popout-1");
	});

	it("stays open while its Space still shows a pane that could not go back", () => {
		const { stays } = closing();

		mocks.popoutWindowStays.mockReturnValue(true);
		expect(stays?.()).toBe(true);
		expect(mocks.popoutWindowStays).toHaveBeenLastCalledWith("popout-1");
		mocks.popoutWindowStays.mockReturnValue(false);
		expect(stays?.()).toBe(false);
	});
});
