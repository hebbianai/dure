import { describe, expect, it } from "vitest";
import {
	conflictsWithAppShortcut,
	menuBarAccelerator,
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

/** What global-hotkey 0.8.0 holds each key as, copied from its platform
 * files: the macOS scancode (src/platform_impl/macos/mod.rs,
 * key_to_scancode), the Windows virtual key (windows/mod.rs, key_to_vk) and
 * the X11 keysym (x11/mod.rs, keycode_to_x11_keysym); null where it has none.
 * It lists every key the recorder ever took, the ones it no longer takes
 * included, so the table shows why they went. */
const NATIVE_KEYS: Record<string, readonly [string | null, string | null, string | null]> = {
	KeyA: ["0x00", "VK_A", "A"],
	KeyB: ["0x0b", "VK_B", "B"],
	KeyC: ["0x08", "VK_C", "C"],
	KeyD: ["0x02", "VK_D", "D"],
	KeyE: ["0x0e", "VK_E", "E"],
	KeyF: ["0x03", "VK_F", "F"],
	KeyG: ["0x05", "VK_G", "G"],
	KeyH: ["0x04", "VK_H", "H"],
	KeyI: ["0x22", "VK_I", "I"],
	KeyJ: ["0x26", "VK_J", "J"],
	KeyK: ["0x28", "VK_K", "K"],
	KeyL: ["0x25", "VK_L", "L"],
	KeyM: ["0x2e", "VK_M", "M"],
	KeyN: ["0x2d", "VK_N", "N"],
	KeyO: ["0x1f", "VK_O", "O"],
	KeyP: ["0x23", "VK_P", "P"],
	KeyQ: ["0x0c", "VK_Q", "Q"],
	KeyR: ["0x0f", "VK_R", "R"],
	KeyS: ["0x01", "VK_S", "S"],
	KeyT: ["0x11", "VK_T", "T"],
	KeyU: ["0x20", "VK_U", "U"],
	KeyV: ["0x09", "VK_V", "V"],
	KeyW: ["0x0d", "VK_W", "W"],
	KeyX: ["0x07", "VK_X", "X"],
	KeyY: ["0x10", "VK_Y", "Y"],
	KeyZ: ["0x06", "VK_Z", "Z"],
	Digit0: ["0x1d", "VK_0", "_0"],
	Digit1: ["0x12", "VK_1", "_1"],
	Digit2: ["0x13", "VK_2", "_2"],
	Digit3: ["0x14", "VK_3", "_3"],
	Digit4: ["0x15", "VK_4", "_4"],
	Digit5: ["0x17", "VK_5", "_5"],
	Digit6: ["0x16", "VK_6", "_6"],
	Digit7: ["0x1a", "VK_7", "_7"],
	Digit8: ["0x1c", "VK_8", "_8"],
	Digit9: ["0x19", "VK_9", "_9"],
	Backquote: ["0x32", "VK_OEM_3", "quoteleft"],
	Minus: ["0x1b", "VK_OEM_MINUS", "minus"],
	Equal: ["0x18", "VK_OEM_PLUS", "equal"],
	BracketLeft: ["0x21", "VK_OEM_4", "bracketleft"],
	BracketRight: ["0x1e", "VK_OEM_6", "bracketright"],
	Backslash: ["0x2a", "VK_OEM_5", "backslash"],
	Semicolon: ["0x29", "VK_OEM_1", "semicolon"],
	Quote: ["0x27", "VK_OEM_7", "leftsinglequotemark"],
	Comma: ["0x2b", "VK_OEM_COMMA", "comma"],
	Period: ["0x2f", "VK_OEM_PERIOD", "period"],
	Slash: ["0x2c", "VK_OEM_2", "slash"],
	Space: ["0x31", "VK_SPACE", "space"],
	Enter: ["0x24", "VK_RETURN", "Return"],
	Tab: ["0x30", "VK_TAB", "Tab"],
	Backspace: ["0x33", "VK_BACK", "BackSpace"],
	Delete: ["0x75", "VK_DELETE", "Delete"],
	Escape: ["0x35", "VK_ESCAPE", "Escape"],
	Insert: ["0x72", "VK_INSERT", "Insert"],
	Home: ["0x73", "VK_HOME", "Home"],
	End: ["0x77", "VK_END", "End"],
	PageUp: ["0x74", "VK_PRIOR", "Page_Up"],
	PageDown: ["0x79", "VK_NEXT", "Page_Down"],
	ArrowLeft: ["0x7b", "VK_LEFT", "Left"],
	ArrowRight: ["0x7c", "VK_RIGHT", "Right"],
	ArrowUp: ["0x7e", "VK_UP", "Up"],
	ArrowDown: ["0x7d", "VK_DOWN", "Down"],
	PrintScreen: ["0x46", "VK_SNAPSHOT", "Print"],
	Pause: [null, "VK_PAUSE", "Pause"],
	F1: ["0x7a", "VK_F1", "F1"],
	F2: ["0x78", "VK_F2", "F2"],
	F3: ["0x63", "VK_F3", "F3"],
	F4: ["0x76", "VK_F4", "F4"],
	F5: ["0x60", "VK_F5", "F5"],
	F6: ["0x61", "VK_F6", "F6"],
	F7: ["0x62", "VK_F7", "F7"],
	F8: ["0x64", "VK_F8", "F8"],
	F9: ["0x65", "VK_F9", "F9"],
	F10: ["0x6d", "VK_F10", "F10"],
	F11: ["0x67", "VK_F11", "F11"],
	F12: ["0x6f", "VK_F12", "F12"],
	F13: ["0x69", "VK_F13", "F13"],
	F14: ["0x6b", "VK_F14", "F14"],
	F15: ["0x71", "VK_F15", "F15"],
	F16: ["0x6a", "VK_F16", "F16"],
	F17: ["0x40", "VK_F17", "F17"],
	F18: ["0x4f", "VK_F18", "F18"],
	F19: ["0x50", "VK_F19", "F19"],
	F20: ["0x5a", "VK_F20", "F20"],
	F21: [null, "VK_F21", "F21"],
	F22: [null, "VK_F22", "F22"],
	F23: [null, "VK_F23", "F23"],
	F24: [null, "VK_F24", "F24"],
	Numpad0: ["0x52", "VK_NUMPAD0", "KP_0"],
	Numpad1: ["0x53", "VK_NUMPAD1", "KP_1"],
	Numpad2: ["0x54", "VK_NUMPAD2", "KP_2"],
	Numpad3: ["0x55", "VK_NUMPAD3", "KP_3"],
	Numpad4: ["0x56", "VK_NUMPAD4", "KP_4"],
	Numpad5: ["0x57", "VK_NUMPAD5", "KP_5"],
	Numpad6: ["0x58", "VK_NUMPAD6", "KP_6"],
	Numpad7: ["0x59", "VK_NUMPAD7", "KP_7"],
	Numpad8: ["0x5b", "VK_NUMPAD8", "KP_8"],
	Numpad9: ["0x5c", "VK_NUMPAD9", "KP_9"],
	NumpadAdd: ["0x45", "VK_ADD", "KP_Add"],
	NumpadSubtract: ["0x4e", "VK_SUBTRACT", "KP_Subtract"],
	NumpadMultiply: ["0x43", "VK_MULTIPLY", "KP_Multiply"],
	NumpadDivide: ["0x4b", "VK_DIVIDE", "KP_Divide"],
	NumpadDecimal: ["0x41", "VK_DECIMAL", "KP_Decimal"],
	NumpadEqual: ["0x51", "VK_E", null],
	NumpadEnter: ["0x4c", "VK_RETURN", null],
};
const NATIVE_COLUMN = { macos: 0, windows: 1, linux: 2 } as const;

/** Keys the parser reads that the recorder leaves out: they toggle a lock or
 * play media as well, or a desktop holds them as another key or not at all.
 * Windows holds the keypad's = as E and its Enter as Enter, and menus draw
 * the keypad's digits as the digit row's. */
const LEFT_OUT = new Set([
	"CapsLock", "NumLock", "ScrollLock", "AudioVolumeDown", "AudioVolumeUp", "AudioVolumeMute",
	"MediaPlay", "MediaPause", "MediaPlayPause", "MediaStop", "MediaTrackNext", "MediaTrackPrevious",
	...Array.from({ length: 10 }, (_, digit) => `Numpad${digit}`),
	"NumpadAdd", "NumpadDecimal", "NumpadDivide", "NumpadEnter", "NumpadEqual", "NumpadMultiply", "NumpadSubtract",
	"PrintScreen", "Pause", "F21", "F22", "F23", "F24",
]);

/** The keys the recorder writes on each desktop. X11 holds Quote as a keysym
 * no key types (leftsinglequotemark), so it could never be held there. */
const RECORDABLE = {
	macos: PARSER_CODES.filter((code) => !LEFT_OUT.has(code)),
	windows: PARSER_CODES.filter((code) => !LEFT_OUT.has(code)),
	linux: PARSER_CODES.filter((code) => !LEFT_OUT.has(code) && code !== "Quote"),
};
const PLATFORMS = ["macos", "windows", "linux"] as const;

/** Keys a page can see that the parser does not read. */
const OTHER_CODES = ["IntlBackslash", "IntlRo", "IntlYen", "ContextMenu", "NumpadComma", "Lang1", "F25", "Help", ""];

type Mods = Partial<Omit<SystemShortcutEvent, "code">>;
/** A press as a US layout types it: `key` is what the key types there. */
const press = (code: string, mods: Mods = {}): SystemShortcutEvent => ({
	code,
	key: /^Key[A-Z]$/.test(code) ? code.slice(3).toLowerCase() : "",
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
		expect(accelerator("F20", { altKey: true })).toBe("Alt+F20");
		for (const code of ["Slash", "Backquote", "BracketLeft", "BracketRight", "Backslash", "Quote", "Semicolon", "Comma", "Period", "Minus", "Equal"]) {
			expect(accelerator(code, { ctrlKey: true, shiftKey: true })).toBe(`Control+Shift+${code}`);
		}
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
		expect(accelerator("KeyK", { altKey: true, metaKey: true, key: "˚" }, "macos")).toBe("Alt+Super+KeyK");
	});

	it("writes a letter by its place on macOS and by the letter it types on Windows and Linux", () => {
		// macOS holds a key by its place; Windows and X11 hold the key that
		// types the letter on the layout in use.
		const qwertz = [
			["KeyY", "z"],
			["KeyZ", "y"],
		];
		const azerty = [
			["KeyQ", "a"],
			["KeyA", "q"],
			["Semicolon", "m"],
		];
		for (const [code, typed] of [...qwertz, ...azerty]) {
			expect(accelerator(code, { ctrlKey: true, altKey: true, key: typed }, "macos"), code).toBe(`Control+Alt+${code}`);
			for (const platform of ["windows", "linux"] as const) {
				expect(accelerator(code, { ctrlKey: true, altKey: true, key: typed }, platform), `${platform} ${code}`).toBe(
					`Control+Alt+Key${typed.toUpperCase()}`,
				);
			}
		}
		// With Shift it types the capital; the key is the same.
		expect(accelerator("KeyY", { ctrlKey: true, shiftKey: true, key: "Z" }, "windows")).toBe("Control+Shift+KeyZ");
		// A key that types no ASCII letter keeps its place: one Control+Alt
		// rewrote, a dead key, another script, and the digit row.
		for (const [code, typed] of [
			["KeyQ", "@"],
			["KeyE", "€"],
			["BracketLeft", "Dead"],
			["KeyZ", "я"],
			["Digit1", "&"],
			["Digit2", "é"],
		]) {
			expect(accelerator(code, { ctrlKey: true, altKey: true, key: typed }, "windows"), code).toBe(`Control+Alt+${code}`);
		}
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

	it("refuses on every desktop a key the parser does not read, and the keys it leaves out", () => {
		for (const platform of PLATFORMS) {
			for (const code of [...OTHER_CODES, ...LEFT_OUT]) {
				expect(accelerator(code, { ctrlKey: true }, platform), `${platform} ${code}`).toBe("unsupported");
			}
		}
	});

	it("refuses Quote on Linux, where X11 holds it as a keysym no key types", () => {
		expect(NATIVE_KEYS.Quote[NATIVE_COLUMN.linux]).toBe("leftsinglequotemark");
		expect(accelerator("Quote", { ctrlKey: true }, "linux")).toBe("unsupported");
		expect(accelerator("Quote", { ctrlKey: true }, "windows")).toBe("Control+Quote");
		expect(accelerator("Quote", { metaKey: true }, "macos")).toBe("Super+Quote");
	});

	it("sends only names the native side's parser reads, and on each desktop the keys it can hold", () => {
		expect(PARSER_CODES.filter((code) => !PARSER_KEY_NAMES.has(code.toUpperCase()))).toEqual([]);
		for (const platform of PLATFORMS) {
			const recorded: string[] = [];
			for (const code of [...PARSER_CODES, ...OTHER_CODES]) {
				const all = { ctrlKey: true, altKey: true, shiftKey: true, metaKey: true };
				const read = readSystemShortcut(press(code, all), platform);
				if (read.kind !== "shortcut") continue;
				const parts = read.accelerator.split("+");
				const key = parts.pop() as string;
				expect(PARSER_KEY_NAMES.has(key.toUpperCase()), key).toBe(true);
				for (const modifier of parts) expect(PARSER_MODIFIER_NAMES.has(modifier.toUpperCase()), modifier).toBe(true);
				recorded.push(key);
			}
			expect(recorded, platform).toEqual(RECORDABLE[platform]);
		}
	});

	it("writes on each desktop only keys its native side holds, each as a key of its own", () => {
		for (const platform of PLATFORMS) {
			const heldAs = new Map<string, string>();
			for (const code of [...Object.keys(NATIVE_KEYS), ...OTHER_CODES]) {
				const written = accelerator(code, { ctrlKey: true }, platform);
				if (!written.startsWith("Control+")) continue;
				const key = written.slice("Control+".length);
				const native = NATIVE_KEYS[key]?.[NATIVE_COLUMN[platform]];
				expect(native, `${platform} holds ${key}`).toBeTruthy();
				expect(heldAs.get(native as string), `${platform}: ${key} is held as the same key`).toBeUndefined();
				heldAs.set(native as string, key);
			}
		}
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
		expect([key("Space", "macos"), key("F12", "windows")]).toEqual(["Space", "F12"]);
	});

	it("shows nothing for text it does not write on that desktop", () => {
		expect(systemShortcutCaps("Control+K", "macos")).toBeNull();
		expect(systemShortcutCaps("Shift+KeyK", "macos")).toBeNull();
		expect(systemShortcutCaps("Control+Numpad4", "windows")).toBeNull();
		expect(systemShortcutCaps("Control+Quote", "linux")).toBeNull();
	});
});

describe("systemShortcutFrom", () => {
	it("keeps a saved shortcut as it writes it", () => {
		expect(systemShortcutFrom("Control+Alt+KeyK", "linux")).toBe("Control+Alt+KeyK");
		expect(systemShortcutFrom(" super + control + keyk ", "macos")).toBe("Control+Super+KeyK");
		expect(systemShortcutFrom("Control+Quote", "macos")).toBe("Control+Quote");
		expect(systemShortcutFrom("Control+Quote", "windows")).toBe("Control+Quote");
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
		"Control+Numpad1",
		"Control+NumpadEnter",
		"Control+PrintScreen",
		"Control+Pause",
		"Control+F24",
	])("reads %j as none on every desktop", (saved) => {
		for (const platform of PLATFORMS) expect(systemShortcutFrom(saved, platform), platform).toBeNull();
	});

	it("reads as none on Linux the Quote that X11 can't hold", () => {
		expect(systemShortcutFrom("Control+Quote", "linux")).toBeNull();
	});
});

describe("menuBarAccelerator", () => {
	it("gives the menu the shortcut where the menu draws it as the key it is", () => {
		expect(menuBarAccelerator("Control+Alt+KeyK", "macos")).toBe("Control+Alt+KeyK");
		expect(menuBarAccelerator("Shift+Super+KeyK", "macos")).toBe("Shift+Super+KeyK");
		for (const platform of ["windows", "linux"] as const) {
			expect(menuBarAccelerator("Control+Alt+KeyK", platform), platform).toBe("Control+Alt+KeyK");
			// The Windows and Super key: the menu draws none, and the Windows
			// tray refused the whole row.
			expect(menuBarAccelerator("Super+KeyK", platform), platform).toBeNull();
			expect(menuBarAccelerator("Control+Super+KeyK", platform), platform).toBeNull();
		}
	});

	it("gives it nothing for no shortcut, or one that desktop doesn't write", () => {
		expect(menuBarAccelerator(null, "macos")).toBeNull();
		expect(menuBarAccelerator("Control+Quote", "linux")).toBeNull();
		expect(menuBarAccelerator("Control+Numpad1", "windows")).toBeNull();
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
