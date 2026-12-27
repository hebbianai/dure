// A key that opens the quick message box from any app (#3098). The native
// side holds it system-wide from accelerator text: modifiers, then one key
// by its `KeyboardEvent.code` name, joined by "+", as "Control+Alt+KeyK".
// The app's own recorder (shortcutBindings.ts) can't make that text: it
// reads `event.key`, which Option rewrites on macOS, and it folds Control and
// Command into one flag. This one reads the key and the four modifiers apart.
// macOS holds a key by its place; Windows and X11 hold the key that types a
// letter on the layout in use, so there a letter is written by the letter it
// types.
import {
	chordEquals,
	chordFromEvent,
	chordFromLabels,
	type KeyChord,
	type ResolvedShortcut,
	resolveShortcuts,
	type ShortcutOverrides,
} from "@/lib/settings/shortcutBindings";
import { composingKey } from "@/lib/ui/imeComposition";
import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

interface SystemKey {
	/** Its cap on macOS, and on Windows and Linux. */
	mac: string;
	other: string;
	/** What a US layout types with it, as `event.key` names it, and with
	 * Shift: what the app's own shortcuts read for the same press. */
	key: string;
	shifted: string;
}

const key = (mac: string, other: string, typed: string, shifted = typed): SystemKey => ({
	mac,
	other,
	key: typed,
	shifted,
});
/** A key whose cap is what it types. */
const printed = (cap: string, shifted: string) => key(cap, cap, cap, shifted);

/** Every key a system-wide shortcut may end in, by its `event.code`, the
 * same on every desktop. Each code is a name the native side's parser reads
 * as that key, and each desktop's native side holds each as a key of its own
 * (systemShortcut.test.ts holds its tables). Left out: lock keys and the media
 * and volume keys, which also toggle a lock or play; the keypad, which
 * Windows holds as other keys (= as E, Enter as Enter) and menus draw as the
 * digit row; and Print Screen, Pause and F21–F24, which macOS can't hold and
 * nobody needs. */
const SYSTEM_KEYS: ReadonlyMap<string, SystemKey> = new Map<string, SystemKey>([
	...[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((letter) => [`Key${letter}`, key(letter, letter, letter.toLowerCase(), letter)] as const),
	...[..."0123456789"].map((digit, at) => [`Digit${digit}`, printed(digit, ")!@#$%^&*("[at])] as const),
	["Backquote", printed("`", "~")],
	["Minus", key("−", "−", "-", "_")],
	["Equal", printed("=", "+")],
	["BracketLeft", printed("[", "{")],
	["BracketRight", printed("]", "}")],
	["Backslash", printed("\\", "|")],
	["Semicolon", printed(";", ":")],
	["Quote", printed("'", '"')],
	["Comma", printed(",", "<")],
	["Period", printed(".", ">")],
	["Slash", printed("/", "?")],
	["Space", key("Space", "Space", " ")],
	["Enter", key("↵", "Enter", "Enter")],
	["Tab", key("⇥", "Tab", "Tab")],
	["Backspace", key("⌫", "Backspace", "Backspace")],
	["Delete", key("⌦", "Delete", "Delete")],
	["Escape", key("⎋", "Esc", "Escape")],
	["Insert", key("Insert", "Insert", "Insert")],
	["Home", key("↖", "Home", "Home")],
	["End", key("↘", "End", "End")],
	["PageUp", key("⇞", "PgUp", "PageUp")],
	["PageDown", key("⇟", "PgDn", "PageDown")],
	["ArrowLeft", key("←", "←", "ArrowLeft")],
	["ArrowRight", key("→", "→", "ArrowRight")],
	["ArrowUp", key("↑", "↑", "ArrowUp")],
	["ArrowDown", key("↓", "↓", "ArrowDown")],
	...Array.from({ length: 20 }, (_, at) => [`F${at + 1}`, key(`F${at + 1}`, `F${at + 1}`, `F${at + 1}`)] as const),
]);

/** A key a desktop's native side can't hold though its parser reads it: X11
 * holds Quote as a keysym no key types (leftsinglequotemark), so another app
 * would seem to hold it. Refused while recording, and read as none when
 * loaded, rather than kept and then failing. */
const NOT_HELD_ON: Partial<Record<DesktopPlatform, ReadonlySet<string>>> = {
	linux: new Set(["Quote"]),
};

/** Whether this desktop's recorder writes a shortcut ending in `code`. */
const writesKey = (code: string, platform: DesktopPlatform) =>
	SYSTEM_KEYS.has(code) && !NOT_HELD_ON[platform]?.has(code);

/** The codes as the native side spells them, by their upper case: its parser
 * reads a name in any case. */
const CODE_BY_UPPER = new Map([...SYSTEM_KEYS.keys()].map((code) => [code.toUpperCase(), code]));

/** The modifiers in the order the accelerator text names them. */
const MODIFIERS = ["Control", "Alt", "Shift", "Super"] as const;
type Modifier = (typeof MODIFIERS)[number];

interface SystemShortcut {
	modifiers: ReadonlySet<Modifier>;
	code: string;
}

/** Control, Alt or Command/Super: without one, a key held system-wide would
 * take ordinary typing from every app. */
const holdsTyping = (modifiers: ReadonlySet<Modifier>) =>
	!(modifiers.has("Control") || modifiers.has("Alt") || modifiers.has("Super"));

function acceleratorText({ modifiers, code }: SystemShortcut): string {
	return [...MODIFIERS.filter((modifier) => modifiers.has(modifier)), code].join("+");
}

/** Accelerator text as this desktop's recorder writes it, or null for text it
 * does not write there: another key, a modifier named twice, none of
 * Control, Alt or Command/Super. Names are read in any case, as the native
 * side reads them. */
function readAccelerator(text: string, platform: DesktopPlatform): SystemShortcut | null {
	const parts = text.split("+").map((part) => part.trim());
	const code = CODE_BY_UPPER.get(parts.pop()?.toUpperCase() ?? "");
	if (!code || !writesKey(code, platform)) return null;
	const modifiers = new Set<Modifier>();
	for (const part of parts) {
		const modifier = MODIFIERS.find((each) => each.toUpperCase() === part.toUpperCase());
		if (!modifier || modifiers.has(modifier)) return null;
		modifiers.add(modifier);
	}
	return holdsTyping(modifiers) ? null : { modifiers, code };
}

/** A saved shortcut as this desktop's recorder writes it, or null when the
 * value is none it could have written. */
export function systemShortcutFrom(value: unknown, platform: DesktopPlatform): string | null {
	const read = typeof value === "string" ? readAccelerator(value, platform) : null;
	return read ? acceleratorText(read) : null;
}

/** The shortcut for the menu to draw beside its row, or null where the menu
 * can't draw it as the key it is: menus on Windows and Linux have no name for
 * the Windows or Super key, and the Windows tray refused the whole row. */
export function menuBarAccelerator(accelerator: string | null, platform: DesktopPlatform): string | null {
	const read = accelerator === null ? null : readAccelerator(accelerator, platform);
	if (!read || (platform !== "macos" && read.modifiers.has("Super"))) return null;
	return acceleratorText(read);
}

/** What a key pressed while recording makes: nothing yet, an end to the
 * recording, a refusal and why, or the shortcut. */
export type SystemShortcutPress =
	/** Modifiers alone so far, or a key of an input method's composition. */
	| { kind: "waiting" }
	/** Escape alone: the recording ends and nothing changes. */
	| { kind: "cancel" }
	/** A key with Shift alone or no modifier. */
	| { kind: "needsModifier" }
	/** A key the native side can't hold. */
	| { kind: "unsupported" }
	| { kind: "shortcut"; accelerator: string };

export interface SystemShortcutEvent {
	code: string;
	/** What the key types on the layout in use. */
	key: string;
	ctrlKey: boolean;
	altKey: boolean;
	shiftKey: boolean;
	metaKey: boolean;
	/** What composingKey reads: the key that ends a composition is the input
	 * method's too. */
	isComposing: boolean;
	keyCode: number;
}

const MODIFIER_CODES = new Set([
	"ControlLeft",
	"ControlRight",
	"AltLeft",
	"AltRight",
	"ShiftLeft",
	"ShiftRight",
	"MetaLeft",
	"MetaRight",
	// Older engines' names for the Command and Windows keys.
	"OSLeft",
	"OSRight",
	"Fn",
	"FnLock",
]);

/** The key as this desktop's native side holds it. A key whose `event.key`
 * is no ASCII letter (one Control+Alt rewrote, a dead key, another script)
 * keeps its place, as do the digits and the other keys. */
function heldCode({ code, key }: SystemShortcutEvent, platform: DesktopPlatform): string {
	if (platform === "macos" || !/^[a-z]$/i.test(key)) return code;
	return `Key${key.toUpperCase()}`;
}

/** Reads one key press while the person records the shortcut on this
 * desktop. */
export function readSystemShortcut(event: SystemShortcutEvent, platform: DesktopPlatform): SystemShortcutPress {
	if (composingKey(event) || MODIFIER_CODES.has(event.code)) return { kind: "waiting" };
	const modifiers = new Set<Modifier>();
	if (event.ctrlKey) modifiers.add("Control");
	if (event.altKey) modifiers.add("Alt");
	if (event.shiftKey) modifiers.add("Shift");
	if (event.metaKey) modifiers.add("Super");
	if (event.code === "Escape" && modifiers.size === 0) return { kind: "cancel" };
	const code = heldCode(event, platform);
	if (!writesKey(code, platform)) return { kind: "unsupported" };
	if (holdsTyping(modifiers)) return { kind: "needsModifier" };
	return { kind: "shortcut", accelerator: acceleratorText({ modifiers, code }) };
}

/** The caps of the four modifiers on this desktop. */
export function systemModifierCaps(platform: DesktopPlatform): Record<Modifier, string> {
	if (platform === "macos") return { Control: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" };
	return { Control: "Ctrl", Alt: "Alt", Shift: "Shift", Super: platform === "windows" ? "Win" : "Super" };
}

/** The shortcut's caps on this desktop, in the order it shows them: on macOS
 * ⌃ ⌥ ⇧ ⌘, elsewhere Ctrl, Alt, Shift, Win or Super, then the key. Null for
 * text this module does not write. */
export function systemShortcutCaps(accelerator: string, platform: DesktopPlatform): string[] | null {
	const read = readAccelerator(accelerator, platform);
	if (!read) return null;
	const caps = systemModifierCaps(platform);
	const pressed = SYSTEM_KEYS.get(read.code) as SystemKey;
	return [
		...MODIFIERS.filter((modifier) => read.modifiers.has(modifier)).map((modifier) => caps[modifier]),
		platform === "macos" ? pressed.mac : pressed.other,
	];
}

/** Each press that runs one of the app's own shortcuts. A range such as
 * ⌘1…⌘9 is each of its chords. */
function appChords(shortcut: ResolvedShortcut): KeyChord[] {
	if (shortcut.rebindable) return shortcut.chord ? [shortcut.chord] : [];
	const chords = shortcut.keys.map((labels) => chordFromLabels(labels));
	const [first, range, last] = chords;
	if (chords.length === 3 && range === null && first && last && /^\d$/.test(first.key) && /^\d$/.test(last.key)) {
		const from = Number(first.key);
		return Array.from({ length: Number(last.key) - from + 1 }, (_, at) => ({ ...first, key: String(from + at) }));
	}
	return chords.filter((chord): chord is KeyChord => chord !== null);
}

/** Whether the shortcut is also one of the app's own, as the Shortcuts page
 * lists them now. They spell their platform key ⌘: Command on macOS and
 * Control elsewhere, so a shortcut with the other one is none of them. The
 * key is compared as a US layout types it, as the app's shortcuts read it. */
export function conflictsWithAppShortcut(
	accelerator: string,
	overrides: ShortcutOverrides,
	platform: DesktopPlatform,
): boolean {
	const read = readAccelerator(accelerator, platform);
	if (!read) return false;
	const mac = platform === "macos";
	if (read.modifiers.has(mac ? "Control" : "Super")) return false;
	const pressed = SYSTEM_KEYS.get(read.code) as SystemKey;
	const shift = read.modifiers.has("Shift");
	const chord = chordFromEvent({
		key: shift ? pressed.shifted : pressed.key,
		metaKey: read.modifiers.has(mac ? "Super" : "Control"),
		ctrlKey: false,
		shiftKey: shift,
		altKey: read.modifiers.has("Alt"),
	});
	return resolveShortcuts(overrides).some(
		(shortcut) => shortcut.source === "app" && appChords(shortcut).some((each) => chordEquals(each, chord)),
	);
}
