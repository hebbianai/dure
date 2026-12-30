// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { requestPinpointBrowser } from "@/lib/design/pinpointBrowserActivation";
import { terminalInputMarker } from "@/lib/terminal/interaction/terminalInputMarker";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { useStore } from "@/store";
import { PinpointLauncher } from "./PinpointLauncher";

vi.mock("./DesignModeBrowserDialog", () => ({
	DesignModeBrowserDialog: ({ open }: { open: boolean }) =>
		open ? <div role="dialog" /> : null,
}));

const original = useStore.getState();
const old = { key: "b", code: "KeyB", altKey: true, shiftKey: true };
const changed = { key: "k", code: "KeyK", ctrlKey: true };
beforeEach(() => {
	vi.stubEnv("DEV", false);
	useStore.setState({
		shortcutOverrides: {
			"pinpoint-browser": { key: "k", mod: true, shift: false, alt: false },
		},
	});
});
afterEach(() => {
	cleanup();
	vi.unstubAllEnvs();
	useStore.setState(original, true);
});

it("opens one dialog from search without a release title bar icon", () => {
	render(<PinpointLauncher />);
	expect(screen.queryByRole("button")).toBeNull();
	act(() => requestPinpointBrowser());
	expect(screen.getAllByRole("dialog")).toHaveLength(1);
});

it("takes the new shortcut and releases the old one", () => {
	render(<PinpointLauncher />);
	expect(fireEvent.keyDown(window, old)).toBe(true);
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(fireEvent.keyDown(window, changed)).toBe(false);
	expect(screen.getByRole("dialog")).toBeTruthy();
});

it("respects clearing the shortcut", () => {
	render(<PinpointLauncher />);
	act(() =>
		useStore.setState({ shortcutOverrides: { "pinpoint-browser": null } }),
	);
	for (const keys of [old, changed])
		expect(fireEvent.keyDown(window, keys)).toBe(true);
	expect(screen.queryByRole("dialog")).toBeNull();
});

it("yields the assigned key to a focused Terminal first input", () => {
	useStore.getState().setUiPrefs({ shortcutTerminalFirst: true });
	render(
		<>
			<PinpointLauncher />
			<textarea {...terminalInputMarker} />
		</>,
	);
	const input = screen.getByRole("textbox");
	input.focus();
	expect(fireEvent.keyDown(input, changed)).toBe(true);
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(fireEvent.keyDown(window, changed)).toBe(false);
	expect(screen.getByRole("dialog")).toBeTruthy();
});

it("keeps the developer menu", () => {
	vi.stubEnv("DEV", true);
	render(<PinpointLauncher />);
	fireEvent.pointerDown(screen.getByRole("button"), {
		button: 0,
		ctrlKey: false,
	});
	expect(screen.getAllByRole("menuitem")).toHaveLength(2);
	expect(screen.getAllByRole("menuitem")[1].textContent).toContain("Ctrl+K");
});

it.each(["macos", "linux"] as const)(
	"labels both developer actions with the catalog defaults on %s",
	(platform) => {
		vi.stubEnv("DEV", true);
		setDesktopPlatform(platform);
		useStore.setState({ shortcutOverrides: {} });
		render(<PinpointLauncher />);
		fireEvent.pointerDown(screen.getByRole("button"), {
			button: 0,
			ctrlKey: false,
		});
		const items = screen.getAllByRole("menuitem");
		expect(items).toHaveLength(2);
		for (const [index, item] of items.entries()) {
			expect(item.firstElementChild?.textContent).toBeTruthy();
			expect(item.lastElementChild?.textContent).toBe(
				(platform === "macos" ? "⇧⌥" : "Shift+Alt+") +
					(index === 0 ? "D" : "B"),
			);
		}
	},
);

it("opens with the default shortcut as macOS sends it", () => {
	setDesktopPlatform("macos");
	useStore.setState({ shortcutOverrides: {} });
	render(<PinpointLauncher />);
	expect(fireEvent.keyDown(window, { ...old, key: "ı" })).toBe(false);
	expect(screen.getByRole("dialog")).toBeTruthy();
});
