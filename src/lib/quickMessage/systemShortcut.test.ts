import { describe, expect, it } from "vitest";
import {
	conflictsWithAppShortcut,
	readSystemShortcut,
	type SystemShortcutEvent,
	systemShortcutCaps,
	systemShortcutFrom,
} from "@/lib/quickMessage/systemShortcut";
import type { ShortcutOverrides } from "@/lib/settings/shortcutBindings";

/** Every key name the native side's parser reads, as it compares them: in
 * upper case, aliases included. Copied from global-hotkey 0.8.0,
 * src/hotkey.rs, `parse_key`. */
const PARSER_KEY_NAMES = new Set([
	"BACKQUOTE", "`", "BACKSLASH", "\\", "BRACKETLEFT", "[", "BRACKETRIGHT", "]", "PAUSE", "PAUSEBREAK",
	"COMMA", ",", "DIGIT0", "0", "DIGIT1", "1", "DIGIT2", "2", "DIGIT3", "3", "DIGIT4", "4", "DIGIT5", "5",
	"DIGIT6", "6", "DIGIT7", "7", "DIGIT8", "8", "DIGIT9", "9", "EQUAL", "=",
	"KEYA", "A", "KEYB", "B", "KEYC", "C", "KEYD", "D", "KEYE", "E", "KEYF", "F", "KEYG", "G", "KEYH", "H",
	"KEYI", "I", "KEYJ", "J", "KEYK", "K", "KEYL", "L", "KEYM", "M", "KEYN", "N", "KEYO", "O", "KEYP", "P",
	"KEYQ", "Q", "KEYR", "R", "KEYS", "S", "KEYT", "T", "KEYU", "U", "KEYV", "V", "KEYW", "W", "KEYX", "X",
	"KEYY", "Y", "KEYZ", "Z", "MINUS", "-", "PERIOD", ".", "QUOTE", "'", "SEMICOLON", ";", "SLASH", "/",
	"BACKSPACE", "CAPSLOCK", "ENTER", "SPACE", "TAB", "DELETE", "END", "HOME", "INSERT", "PAGEDOWN", "PAGEUP",
	"PRINTSCREEN", "SCROLLLOCK", "ARROWDOWN", "DOWN", "ARROWLEFT", "LEFT", "ARROWRIGHT", "RIGHT", "ARROWUP", "UP",
	"NUMLOCK", "NUMPAD0", "NUM0", "NUMPAD1", "NUM1", "NUMPAD2", "NUM2", "NUMPAD3", "NUM3", "NUMPAD4", "NUM4",
	"NUMPAD5", "NUM5", "NUMPAD6", "NUM6", "NUMPAD7", "NUM7", "NUMPAD8", "NUM8", "NUMPAD9", "NUM9",
	"NUMPADADD", "NUMADD", "NUMPADPLUS", "NUMPLUS", "NUMPADDECIMAL", "NUMDECIMAL", "NUMPADDIVIDE", "NUMDIVIDE",
	"NUMPADENTER", "NUMENTER", "NUMPADEQUAL", "NUMEQUAL", "NUMPADMULTIPLY", "NUMMULTIPLY", "NUMPADSUBTRACT",
	"NUMSUBTRACT", "ESCAPE", "ESC", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
	"AUDIOVOLUMEDOWN", "VOLUMEDOWN", "AUDIOVOLUMEUP", "VOLUMEUP", "AUDIOVOLUMEMUTE", "VOLUMEMUTE",
	"MEDIAPLAY", "MEDIAPAUSE", "MEDIAPLAYPAUSE", "MEDIASTOP", "MEDIATRACKNEXT", "MEDIATRACKPREV",
	"MEDIATRACKPREVIOUS", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
]);

/** The modifier names the same parser reads. */
const PARSER_MODIFIER_NAMES = new Set([
	"OPTION", "ALT", "CONTROL", "CTRL", "COMMAND", "CMD", "SUPER", "SHIFT",
	"COMMANDORCONTROL", "COMMANDORCTRL", "CMDORCTRL", "CMDORCONTROL",
]);

/** Each key the parser reads, by the `KeyboardEvent.code` a page sees. */
const PARSER_CODES = [
	"Backquote", "Backslash", "BracketLeft", "BracketRight", "Pause", "Comma",
	...Array.from({ length: 10 }, (_, digit) => `Digit${digit}`),
	"Equal", ...[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((letter) => `Key${letter}`),
	"Minus", "Period", "Quote", "Semicolon", "Slash", "Backspace", "CapsLock", "Enter", "Space", "Tab",
	"Delete", "End", "Home", "Insert", "PageDown", "PageUp", "PrintScreen", "ScrollLock",
	"ArrowDown", "ArrowLeft", "ArrowRight", "ArrowUp", "NumLock",
	...Array.from({ length: 10 }, (_, digit) => `Numpad${digit}`),
	"NumpadAdd", "NumpadDecimal", "NumpadDivide", "NumpadEnter", "NumpadEqual", "NumpadMultiply",
	"NumpadSubtract", "Escape", ...Array.from({ length: 24 }, (_, at) => `F${at + 1}`),
	"AudioVolumeDown", "AudioVolumeUp", "AudioVolumeMute", "MediaPlay", "MediaPause", "MediaPlayPause",
	"MediaStop", "MediaTrackNext", "MediaTrackPrevious",
];

/** Keys the parser reads that the recorder leaves out: they toggle a lock or
 * play media as well. */
const LEFT_OUT = new Set([
	"CapsLock", "NumLock", "ScrollLock", "AudioVolumeDown", "AudioVolumeUp", "AudioVolumeMute",
	"MediaPlay", "MediaPause", "MediaPlayPause", "MediaStop", "MediaTrackNext", "MediaTrackPrevious",
]);

/** Keys a page can see that the parser does not read. */
const OTHER_CODES = ["IntlBackslash", "IntlRo", "IntlYen", "ContextMenu", "NumpadComma", "Lang1", "F25", "Help", ""];

type Mods = Partial<Omit<SystemShortcutEvent, "code">>;
const press = (code: string, mods: Mods = {}): SystemShortcutEvent => ({
	code,
	ctrlKey: false,
	altKey: false,
	shiftKey: false,
	metaKey: false,
	isComposing: false,
	keyCode: 0,
	...mods,
});
const accelerator = (code: string, mods: Mods = {}, platform: "macos" | "windows" | "linux" = "windows") => {
	const read = readSystemShortcut(press(code, mods), platform);
	return read.kind === "shortcut" ? read.accelerator : read.kind;
};

describe("readSystemShortcut", () => {
	it("names the key by its place and the modifiers apart", () => {
		expect(accelerator("KeyK", { ctrlKey: true, altKey: true })).toBe("Control+Alt+KeyK");
		expect(accelerator("Digit5", { metaKey: true })).toBe("Super+Digit5");
		expect(accelerator("Space", { ctrlKey: true })).toBe("Control+Space");
		expect(accelerator("ArrowUp", { altKey: true })).toBe("Alt+ArrowUp");
		expect(accelerator("ArrowLeft", { metaKey: true, shiftKey: true })).toBe("Shift+Super+ArrowLeft");
		expect(accelerator("F5", { ctrlKey: true })).toBe("Control+F5");
		expect(accelerator("F24", { altKey: true })).toBe("Alt+F24");
		for (const code of ["Slash", "Backquote", "BracketLeft", "BracketRight", "Backslash", "Quote", "Semicolon", "Comma", "Period", "Minus", "Equal"]) {
			expect(accelerator(code, { ctrlKey: true, shiftKey: true })).toBe(`Control+Shift+${code}`);
		}
		expect(accelerator("NumpadAdd", { ctrlKey: true })).toBe("Control+NumpadAdd");
	});

	it("takes each of Control, Alt and Command alone, and all four in one order", () => {
		expect(accelerator("KeyK", { ctrlKey: true })).toBe("Control+KeyK");
		expect(accelerator("KeyK", { altKey: true })).toBe("Alt+KeyK");
		expect(accelerator("KeyK", { metaKey: true })).toBe("Super+KeyK");
		expect(accelerator("KeyK", { metaKey: true, shiftKey: true, altKey: true, ctrlKey: true })).toBe(
			"Control+Alt+Shift+Super+KeyK",
		);
	});

	it("reads the key's place, not what Option makes it type on macOS", () => {
		const optionK = { ...press("KeyK", { altKey: true, metaKey: true }), key: "˚" };
		expect(readSystemShortcut(optionK, "macos")).toEqual({ kind: "shortcut", accelerator: "Alt+Super+KeyK" });
	});

	it("waits while only modifiers are down, and on an input method's keys", () => {
		for (const code of ["ControlLeft", "ControlRight", "AltLeft", "AltRight", "ShiftLeft", "ShiftRight", "MetaLeft", "MetaRight", "OSLeft"]) {
			expect(accelerator(code, { ctrlKey: true, shiftKey: true }), code).toBe("waiting");
		}
		expect(accelerator("KeyK", { ctrlKey: true, isComposing: true })).toBe("waiting");
		// WebKit sends the key that ends a composition after it, as keyCode 229.
		expect(accelerator("Enter", { ctrlKey: true, keyCode: 229 })).toBe("waiting");
	});

	it("refuses a key with Shift alone or no modifier", () => {
		expect(accelerator("KeyK")).toBe("needsModifier");
		expect(accelerator("KeyK", { shiftKey: true })).toBe("needsModifier");
		expect(accelerator("Space")).toBe("needsModifier");
		expect(accelerator("F5", { shiftKey: true })).toBe("needsModifier");
	});

	it("ends at Escape alone and never records it", () => {
		expect(accelerator("Escape")).toBe("cancel");
		expect(accelerator("Escape", { shiftKey: true })).toBe("needsModifier");
		expect(accelerator("Escape", { ctrlKey: true })).toBe("Control+Escape");
	});

	it("refuses a key the parser does not read, and the keys it leaves out", () => {
		for (const code of [...OTHER_CODES, ...LEFT_OUT]) {
			expect(accelerator(code, { ctrlKey: true }), code).toBe("unsupported");
		}
	});

	it("refuses the keys a desktop's native side has no code for", () => {
		for (const code of ["Pause", "F21", "F22", "F23", "F24"]) {
			expect(accelerator(code, { metaKey: true }, "macos"), code).toBe("unsupported");
			expect(accelerator(code, { ctrlKey: true }, "linux"), code).toBe(`Control+${code}`);
		}
		for (const code of ["NumpadEnter", "NumpadEqual"]) {
			expect(accelerator(code, { ctrlKey: true }, "linux"), code).toBe("unsupported");
			expect(accelerator(code, { metaKey: true }, "macos"), code).toBe(`Super+${code}`);
		}
	});

	it("sends only names the native side's parser reads, and every one it reads but the keys left out", () => {
		expect(PARSER_CODES.filter((code) => !PARSER_KEY_NAMES.has(code.toUpperCase()))).toEqual([]);
		const recorded: string[] = [];
		for (const code of [...PARSER_CODES, ...OTHER_CODES]) {
			const read = readSystemShortcut(press(code, { ctrlKey: true, altKey: true, shiftKey: true, metaKey: true }), "windows");
			if (read.kind !== "shortcut") continue;
			const parts = read.accelerator.split("+");
			const key = parts.pop() as string;
			expect(PARSER_KEY_NAMES.has(key.toUpperCase()), key).toBe(true);
			for (const modifier of parts) expect(PARSER_MODIFIER_NAMES.has(modifier.toUpperCase()), modifier).toBe(true);
			recorded.push(key);
		}
		expect(recorded).toEqual(PARSER_CODES.filter((code) => !LEFT_OUT.has(code)));
	});
});

describe("systemShortcutCaps", () => {
	it("shows the modifiers in each desktop's order and names, then the key", () => {
		const all = "Control+Alt+Shift+Super+KeyK";
		expect(systemShortcutCaps(all, "macos")).toEqual(["⌃", "⌥", "⇧", "⌘", "K"]);
		expect(systemShortcutCaps(all, "windows")).toEqual(["Ctrl", "Alt", "Shift", "Win", "K"]);
		expect(systemShortcutCaps(all, "linux")).toEqual(["Ctrl", "Alt", "Shift", "Super", "K"]);
		expect(systemShortcutCaps("Super+Control+KeyK", "macos")).toEqual(["⌃", "⌘", "K"]);
	});

	it("shows the key as each desktop names it", () => {
		const key = (code: string, platform: "macos" | "windows") => {
			const caps = systemShortcutCaps(`Control+${code}`, platform) ?? [];
			return caps[caps.length - 1];
		};
		expect([key("Enter", "macos"), key("Enter", "windows")]).toEqual(["↵", "Enter"]);
		expect([key("Backspace", "macos"), key("Backspace", "windows")]).toEqual(["⌫", "Backspace"]);
		expect([key("Escape", "macos"), key("Escape", "windows")]).toEqual(["⎋", "Esc"]);
		expect([key("ArrowLeft", "macos"), key("ArrowLeft", "windows")]).toEqual(["←", "←"]);
		expect([key("Digit7", "macos"), key("Minus", "windows"), key("Slash", "windows")]).toEqual(["7", "−", "/"]);
		expect([key("Space", "macos"), key("F12", "windows"), key("Numpad4", "windows")]).toEqual(["Space", "F12", "Num 4"]);
	});

	it("shows nothing for text it does not write", () => {
		expect(systemShortcutCaps("Control+K", "macos")).toBeNull();
		expect(systemShortcutCaps("Shift+KeyK", "macos")).toBeNull();
	});
});

describe("systemShortcutFrom", () => {
	it("keeps a saved shortcut as it writes it", () => {
		expect(systemShortcutFrom("Control+Alt+KeyK")).toBe("Control+Alt+KeyK");
		expect(systemShortcutFrom(" super + control + keyk ")).toBe("Control+Super+KeyK");
	});

	it.each([
		undefined,
		null,
		3,
		["Control+KeyK"],
		"",
		"KeyK",
		"Shift+KeyK",
		"Control+Control+KeyK",
		"Control+K",
		"Ctrl+KeyK",
		"Control+CapsLock",
		"Control+KeyK+Alt",
		"Control+",
	])("reads %j as none", (saved) => {
		expect(systemShortcutFrom(saved)).toBeNull();
	});
});

describe("conflictsWithAppShortcut", () => {
	const mac = (accelerator: string, overrides: ShortcutOverrides = {}) =>
		conflictsWithAppShortcut(accelerator, overrides, "macos");
	const windows = (accelerator: string) => conflictsWithAppShortcut(accelerator, {}, "windows");

	it("reads the app's ⌘ as Command on macOS and Control elsewhere", () => {
		expect(mac("Super+KeyP")).toBe(true);
		expect(mac("Control+KeyP")).toBe(false);
		expect(mac("Control+Super+KeyP")).toBe(false);
		expect(windows("Control+KeyP")).toBe(true);
		expect(windows("Super+KeyP")).toBe(false);
		expect(conflictsWithAppShortcut("Control+KeyP", {}, "linux")).toBe(true);
	});

	it("tells keys with Shift from those without, as the app's shortcuts do", () => {
		expect(mac("Super+Shift+KeyT")).toBe(true);
		expect(mac("Super+KeyT")).toBe(false);
		expect(mac("Super+Shift+Slash")).toBe(true);
		expect(mac("Super+Slash")).toBe(false);
		// ⌘+ reads = and + alike, and Shift with them.
		expect(mac("Super+Equal")).toBe(true);
		expect(mac("Super+Shift+Equal")).toBe(true);
		expect(mac("Super+Minus")).toBe(true);
	});

	it("finds each key of a range, arrows, Enter and Option chords", () => {
		expect(mac("Super+Digit3")).toBe(true);
		expect(mac("Super+Digit9")).toBe(true);
		expect(mac("Super+Shift+Digit3")).toBe(false);
		expect(mac("Alt+Super+ArrowLeft")).toBe(true);
		expect(mac("Shift+Super+Enter")).toBe(true);
		expect(mac("Alt+Shift+KeyD")).toBe(true);
		expect(mac("Alt+KeyD")).toBe(false);
	});

	it("follows the person's own keys for the app's shortcuts", () => {
		expect(mac("Super+KeyP", { "native-search": { mod: true, shift: false, alt: false, key: "k" } })).toBe(false);
		expect(mac("Super+KeyK", { "native-search": { mod: true, shift: false, alt: false, key: "k" } })).toBe(true);
		expect(mac("Super+KeyP", { "native-search": null })).toBe(false);
	});

	it("leaves out the terminal's own keys and text it does not write", () => {
		expect(mac("Super+KeyC")).toBe(false);
		expect(mac("Super+ArrowLeft")).toBe(false);
		expect(mac("Super+P")).toBe(false);
	});
});
