// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { QuickMessageShortcutState } from "@/lib/ipc/quickMessage";

const mocks = vi.hoisted(() => ({
	set: vi.fn(async (_accelerator: string | null): Promise<QuickMessageShortcutState> => "registered"),
}));

// The native side stands in here: each test says what it answers.
vi.mock("@/lib/quickMessage/quickMessageShortcut", async (importOriginal) => {
	const real = await importOriginal<typeof import("@/lib/quickMessage/quickMessageShortcut")>();
	return {
		...real,
		applyQuickMessageShortcut: (accelerator: string | null) =>
			real.applyQuickMessageShortcut(accelerator, { available: () => true, set: mocks.set }),
	};
});

import { QuickMessageShortcutSetting } from "@/components/settings/QuickMessageShortcutSetting";
import { ShortcutsPage } from "@/components/settings/ShortcutsPage";
import { t } from "@/lib/i18n";
import { applyQuickMessageShortcut, useQuickMessageShortcutAnswer } from "@/lib/quickMessage/quickMessageShortcut";
import { isShortcutCaptureActive } from "@/lib/settings/shortcutBindings";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";

afterEach(() => {
	cleanup();
	mocks.set.mockReset();
	mocks.set.mockImplementation(async () => "registered");
	useStore.setState({ quickMessageShortcut: null, shortcutOverrides: {} });
	useQuickMessageShortcutAnswer.setState({ last: null });
});

/** The settings row named `name`, by the name Settings search finds it by. */
function settingRow(name: string): HTMLElement {
	const found = [...document.querySelectorAll<HTMLElement>("[data-setting]")].find(
		(each) => each.getAttribute("data-setting") === name,
	);
	if (!found) throw new Error(`no setting ${name}`);
	return found;
}
const quickRow = () => settingRow(t("app.quickMessage.title"));
const recorder = () => within(quickRow()).getAllByRole("button")[0];
const keyCaps = () => [...quickRow().querySelectorAll("kbd")].map((each) => each.textContent);

const press = (code: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) =>
	act(async () => {
		fireEvent.keyDown(window, { code, ...mods });
	});

const STATUS_LINES = [
	"settings.shortcuts.quickMessage.taken",
	"settings.shortcuts.quickMessage.unsupported",
	"settings.shortcuts.quickMessage.notHeld",
];
const statusLines = () => STATUS_LINES.filter((key) => screen.queryByText(t(key)) !== null);

describe("QuickMessageShortcutSetting", () => {
	it("records a key with Control, Alt or Command and asks the native side to hold it", async () => {
		render(<QuickMessageShortcutSetting />);
		expect(within(quickRow()).getByText(t("settings.shortcuts.quickMessage.notSet"))).toBeTruthy();
		expect(screen.getByText(t("settings.shortcuts.quickMessage.desc"))).toBeTruthy();

		fireEvent.click(recorder());
		expect(isShortcutCaptureActive()).toBe(true);
		expect(within(quickRow()).getByText(t("settings.shortcuts.capture.pressKey"))).toBeTruthy();

		// Modifiers alone wait; a bare key and Shift alone are refused.
		await press("ControlLeft", { ctrlKey: true });
		expect(within(quickRow()).getByText(t("settings.shortcuts.capture.pressKey"))).toBeTruthy();
		await press("KeyK", { shiftKey: true });
		const include = t("settings.shortcuts.quickMessage.includeModifier", { control: "Ctrl", alt: "Alt", command: "Super" });
		expect(within(quickRow()).getByText(include)).toBeTruthy();
		// The key that ends an input method's composition is the input method's.
		fireEvent.keyDown(window, { code: "Enter", ctrlKey: true, keyCode: 229 });
		expect(within(quickRow()).getByText(include)).toBeTruthy();
		await press("CapsLock", { ctrlKey: true });
		expect(within(quickRow()).getByText(t("settings.shortcuts.quickMessage.notHeld"))).toBeTruthy();
		expect(isShortcutCaptureActive()).toBe(true);
		expect(mocks.set).not.toHaveBeenCalled();

		await press("KeyK", { ctrlKey: true, altKey: true });
		expect(isShortcutCaptureActive()).toBe(false);
		expect(useStore.getState().quickMessageShortcut).toBe("Control+Alt+KeyK");
		expect(mocks.set.mock.calls).toEqual([["Control+Alt+KeyK"]]);
		expect(keyCaps()).toEqual(["Ctrl", "Alt", "K"]);
		expect(statusLines()).toEqual([]);
	});

	it("ends recording at Escape, a press elsewhere or the window going to the back, and keeps the key", async () => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		render(<QuickMessageShortcutSetting />);
		const ended = [
			() => fireEvent.keyDown(window, { code: "Escape" }),
			() => fireEvent.pointerDown(document.body),
			() => fireEvent.blur(window),
		];
		for (const end of ended) {
			fireEvent.click(recorder());
			expect(isShortcutCaptureActive()).toBe(true);
			await act(async () => {
				end();
			});
			expect(isShortcutCaptureActive()).toBe(false);
			expect(keyCaps()).toEqual(["Ctrl", "Alt", "K"]);
		}
		// A press on the recorder itself goes on recording.
		fireEvent.click(recorder());
		fireEvent.pointerDown(recorder());
		expect(isShortcutCaptureActive()).toBe(true);
		await press("Escape");
		expect(useStore.getState().quickMessageShortcut).toBe("Control+Alt+KeyK");
		expect(mocks.set).not.toHaveBeenCalled();
	});

	it("clears the key and asks the native side to let it go", async () => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		mocks.set.mockImplementation(async () => "off");
		render(<QuickMessageShortcutSetting />);
		await act(async () => {
			fireEvent.click(within(quickRow()).getByRole("button", { name: t("settings.shortcuts.unassign") }));
		});
		expect(useStore.getState().quickMessageShortcut).toBeNull();
		expect(mocks.set.mock.calls).toEqual([[null]]);
		expect(within(quickRow()).getByText(t("settings.shortcuts.quickMessage.notSet"))).toBeTruthy();
		expect(within(quickRow()).queryByRole("button", { name: t("settings.shortcuts.unassign") })).toBeNull();
		expect(statusLines()).toEqual([]);
	});

	it.each([
		["taken", ["settings.shortcuts.quickMessage.taken"]],
		["unsupported", ["settings.shortcuts.quickMessage.unsupported"]],
		["invalid", ["settings.shortcuts.quickMessage.notHeld"]],
		["failed", ["settings.shortcuts.quickMessage.notHeld"]],
		["registered", []],
		["off", []],
	] as const)("says what the native side's %s answer means, once", async (answer, lines) => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		render(<QuickMessageShortcutSetting />);
		mocks.set.mockImplementation(async () => answer);
		await act(() => applyQuickMessageShortcut("Control+Alt+KeyK"));
		expect(statusLines()).toEqual(lines);
	});

	it("says nothing of an answer about another key", async () => {
		useStore.setState({ quickMessageShortcut: "Control+Alt+KeyK" });
		render(<QuickMessageShortcutSetting />);
		mocks.set.mockImplementation(async () => "taken");
		await act(() => applyQuickMessageShortcut("Control+Alt+KeyJ"));
		expect(statusLines()).toEqual([]);
	});

	it("marks a key that also runs one of the app's own shortcuts, as each desktop reads it", () => {
		const conflict = () => within(quickRow()).queryByText(t("common.conflict")) !== null;
		useStore.setState({ quickMessageShortcut: "Control+KeyP" });
		const view = render(<QuickMessageShortcutSetting />);
		expect(conflict()).toBe(true);
		view.unmount();

		useStore.setState({ quickMessageShortcut: "Super+KeyP" });
		render(<QuickMessageShortcutSetting />);
		expect(conflict()).toBe(false);
		cleanup();

		setDesktopPlatform("macos");
		render(<QuickMessageShortcutSetting />);
		expect(conflict()).toBe(true);
		expect(keyCaps()).toEqual(["⌘", "P"]);
		cleanup();

		useStore.setState({ quickMessageShortcut: "Control+KeyP" });
		render(<QuickMessageShortcutSetting />);
		expect(conflict()).toBe(false);
		expect(keyCaps()).toEqual(["⌃", "P"]);
	});

	it("lets the app's shortcuts go when it closes while recording", () => {
		const view = render(<QuickMessageShortcutSetting />);
		fireEvent.click(recorder());
		expect(isShortcutCaptureActive()).toBe(true);
		view.unmount();
		expect(isShortcutCaptureActive()).toBe(false);
	});
});

describe("Quick message on Settings › Shortcuts", () => {
	it("sits above the list and takes over from the list's recorder", async () => {
		render(<ShortcutsPage />);
		const listed = settingRow(t("common.unifiedSearch"));
		expect(quickRow().compareDocumentPosition(listed) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

		fireEvent.click(within(listed).getAllByRole("button")[0]);
		expect(within(listed).getByText(t("settings.shortcuts.capture.pressKey"))).toBeTruthy();
		fireEvent.click(recorder());
		// The list stops and the row records, and the app's shortcuts stay held.
		expect(within(listed).queryByText(t("settings.shortcuts.capture.pressKey"))).toBeNull();
		expect(within(quickRow()).getByText(t("settings.shortcuts.capture.pressKey"))).toBeTruthy();
		expect(isShortcutCaptureActive()).toBe(true);

		await press("KeyK", { ctrlKey: true, altKey: true });
		expect(useStore.getState().quickMessageShortcut).toBe("Control+Alt+KeyK");
		expect(useStore.getState().shortcutOverrides).toEqual({});
		expect(isShortcutCaptureActive()).toBe(false);
	});
});
