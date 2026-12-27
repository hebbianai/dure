// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	type CatalogShortcut,
	installCatalogShortcuts,
	useCatalogShortcuts,
	useShortcutKeys,
} from "@/lib/settings/catalogShortcuts";
import { setShortcutCaptureActive } from "@/lib/settings/shortcutBindings";
import { TERMINAL_INPUT_ATTRIBUTE } from "@/lib/terminal/interaction/terminalInputMarker";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";

const removers: (() => void)[] = [];

function install(...args: Parameters<typeof installCatalogShortcuts>) {
	removers.push(installCatalogShortcuts(...args));
}

/** Ctrl+N, the same catalog chord, which a terminal sends as ^N. */
const CTRL = { metaKey: false, ctrlKey: true };

/** ⌘N, quick-dispatch's catalog chord. */
function press(target: EventTarget = window, init: KeyboardEventInit = {}) {
	const event = new KeyboardEvent("keydown", {
		key: "n",
		metaKey: true,
		bubbles: true,
		cancelable: true,
		...init,
	});
	act(() => {
		target.dispatchEvent(event);
	});
	return event;
}

function focusedInside(className: string, role?: string) {
	const container = document.createElement("div");
	container.className = className;
	if (role) container.setAttribute("role", role);
	const input = document.createElement("textarea");
	container.append(input);
	document.body.append(container);
	input.focus();
	return input;
}

/** A focused terminal input, marked the way terminal views mark theirs. */
function focusedTerminalInput() {
	const input = focusedInside("plain");
	input.setAttribute(TERMINAL_INPUT_ATTRIBUTE, "");
	return input;
}

function setTerminalFirst(shortcutTerminalFirst: boolean) {
	useStore.setState({
		uiPrefs: { ...useStore.getState().uiPrefs, shortcutTerminalFirst },
	});
}

function binding(overrides: Partial<CatalogShortcut> = {}): CatalogShortcut {
	return { id: "quick-dispatch", yieldTo: [], run: vi.fn(), ...overrides };
}

describe("catalog shortcuts", () => {
	beforeEach(() => {
		useStore.setState({ shortcutOverrides: {} });
		setTerminalFirst(false);
		setShortcutCaptureActive(false);
	});
	afterEach(() => {
		for (const remove of removers.splice(0)) remove();
		cleanup();
		setShortcutCaptureActive(false);
		document.body.replaceChildren();
	});

	it("runs the bound chord, takes it, and follows reassignment at keypress time", () => {
		const shortcut = binding();
		install("capture", [shortcut]);

		expect(press().defaultPrevented).toBe(true);
		expect(shortcut.run).toHaveBeenCalledTimes(1);
		expect(press(window, { shiftKey: true }).defaultPrevented).toBe(false);

		useStore.setState({
			shortcutOverrides: {
				"quick-dispatch": { key: "k", mod: true, shift: false, alt: false },
			},
		});
		expect(press().defaultPrevented).toBe(false);
		expect(press(window, { key: "k" }).defaultPrevented).toBe(true);

		useStore.setState({ shortcutOverrides: { "quick-dispatch": null } });
		expect(press(window, { key: "k" }).defaultPrevented).toBe(false);
		expect(shortcut.run).toHaveBeenCalledTimes(2);
	});

	it("stays quiet while Settings captures a chord and after removal", () => {
		const shortcut = binding();
		const remove = installCatalogShortcuts("capture", [shortcut]);
		setShortcutCaptureActive(true);
		expect(press().defaultPrevented).toBe(false);
		setShortcutCaptureActive(false);
		remove();
		expect(press().defaultPrevented).toBe(false);
		expect(shortcut.run).not.toHaveBeenCalled();
	});

	it("leaves the key alone when the command has nothing to act on", () => {
		const idle = binding({ run: vi.fn(() => false) });
		const later = binding();
		install("capture", [idle, later]);

		expect(press().defaultPrevented).toBe(false);
		expect(idle.run).toHaveBeenCalledTimes(1);
		// The first binding for the chord claimed it, so no other one runs.
		expect(later.run).not.toHaveBeenCalled();
	});

	it("yields to a focused terminal only when Terminal first is chosen", () => {
		const yielding = binding({ yieldTo: ["terminal-first"] });
		install("capture", [yielding]);
		const terminal = focusedTerminalInput();

		expect(press(terminal, CTRL).defaultPrevented).toBe(true);
		setTerminalFirst(true);
		expect(press(terminal, CTRL).defaultPrevented).toBe(false);
		expect(yielding.run).toHaveBeenCalledTimes(1);

		// Elsewhere the preference does not apply.
		const field = focusedInside("form");
		expect(press(field, CTRL).defaultPrevented).toBe(true);
		expect(yielding.run).toHaveBeenCalledTimes(2);
	});

	it("keeps a chord the terminal would drop, Terminal first included", () => {
		const yielding = binding({ yieldTo: ["terminal-first"] });
		install("capture", [yielding]);
		setTerminalFirst(true);

		// A terminal sends no ⌘ chord to its session, so ⌘N stays with Dure.
		expect(press(focusedTerminalInput()).defaultPrevented).toBe(true);
		expect(yielding.run).toHaveBeenCalledTimes(1);
	});

	it("never yields without a stated rule, Terminal first included", () => {
		const terminalCommand = binding();
		install("capture", [terminalCommand]);
		setTerminalFirst(true);

		expect(press(focusedTerminalInput(), CTRL).defaultPrevented).toBe(true);
		expect(terminalCommand.run).toHaveBeenCalledTimes(1);
	});

	it.each([
		["code-editor", "cm-editor", undefined],
		["text-entry", "plain", undefined],
		["dialog", "plain", "dialog"],
		["dialog", "plain", "alertdialog"],
	] as const)(
		"yields to a %s (%s %s) and hands the key to the next binding",
		(rule, className, role) => {
			const yielding = binding({ yieldTo: [rule] });
			const next = binding();
			install("bubble", [yielding, next]);

			expect(press(focusedInside(className, role)).defaultPrevented).toBe(true);
			expect(yielding.run).not.toHaveBeenCalled();
			expect(next.run).toHaveBeenCalledTimes(1);
		},
	);

	it("takes a held key's repeats without running them again when asked", () => {
		const once = binding({ ignoreRepeat: true });
		install("capture", [once]);

		expect(press().defaultPrevented).toBe(true);
		expect(press(window, { repeat: true }).defaultPrevented).toBe(true);
		expect(once.run).toHaveBeenCalledTimes(1);
	});

	it("runs before the focused element in capture and keeps the key from it when asked", () => {
		const exclusive = binding({ stopPropagation: true });
		install("capture", [exclusive]);
		const terminal = focusedTerminalInput();
		const reachedTerminal = vi.fn();
		terminal.addEventListener("keydown", reachedTerminal);

		expect(press(terminal).defaultPrevented).toBe(true);
		expect(reachedTerminal).not.toHaveBeenCalled();

		const remove = removers.pop();
		remove?.();
		install("capture", [binding()]);
		press(terminal);
		expect(reachedTerminal).toHaveBeenCalledTimes(1);
	});

	it("runs after the focused element in bubble, which can stop it", () => {
		const late = binding();
		install("bubble", [late]);
		const field = focusedInside("plain");
		field.addEventListener("keydown", (event) => event.stopPropagation());

		expect(press(field).defaultPrevented).toBe(false);
		expect(late.run).not.toHaveBeenCalled();
		press();
		expect(late.run).toHaveBeenCalledTimes(1);
	});

	it("runs the latest render's bindings and stops listening on unmount", () => {
		const first = vi.fn();
		const second = vi.fn();
		const { rerender, unmount } = renderHook(
			({ run }) =>
				useCatalogShortcuts("capture", [
					{ id: "quick-dispatch", yieldTo: [], run },
				]),
			{ initialProps: { run: first } },
		);
		press();
		rerender({ run: second });
		press();
		unmount();
		expect(press().defaultPrevented).toBe(false);
		expect(first).toHaveBeenCalledTimes(1);
		expect(second).toHaveBeenCalledTimes(1);
	});

	it("shows the keys bound now, and none once cleared", () => {
		const { result } = renderHook(() => useShortcutKeys("quick-dispatch"));
		expect(result.current).toEqual(["Ctrl", "N"]);
		act(() => {
			useStore.setState({
				shortcutOverrides: {
					"quick-dispatch": { key: "k", mod: true, shift: true, alt: false },
				},
			});
		});
		expect(result.current).toEqual(["Ctrl", "Shift", "K"]);
		act(() => {
			useStore.setState({ shortcutOverrides: { "quick-dispatch": null } });
		});
		expect(result.current).toEqual([]);
	});

	it("shows macOS glyphs on macOS and Ctrl/Shift on Windows", () => {
		setDesktopPlatform("macos");
		const mac = renderHook(() => useShortcutKeys("quick-dispatch"));
		expect(mac.result.current).toEqual(["⌘", "N"]);
		mac.unmount();

		setDesktopPlatform("windows");
		const win = renderHook(() => useShortcutKeys("new-desktop"));
		expect(win.result.current).toEqual(["Ctrl", "Shift", "T"]);
		win.unmount();
	});
});
