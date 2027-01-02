// Canonical shortcuts wired into the app. Binding definitions stay semantic
// and allocation-free; the Settings surface resolves message IDs with t().

/** A shortcut shown in Settings. `command` is a semantic message ID or a
 * canonical literal, and `keys` lists simultaneous key-cap sequences. */
export interface Shortcut {
	readonly id: string;
	readonly command: string;
	readonly keys: readonly (readonly string[])[];
	readonly source: "app" | "terminal";
}

export type ShortcutDefinition = Omit<Shortcut, "id">;

function shortcut(
	source: ShortcutDefinition["source"],
	command: string,
	...keys: (readonly string[])[]
): ShortcutDefinition {
	for (const sequence of keys) Object.freeze(sequence);
	return Object.freeze({ command, keys: Object.freeze(keys), source });
}

function appShortcut(
	command: string,
	...keys: (readonly string[])[]
): ShortcutDefinition {
	return shortcut("app", command, ...keys);
}

function terminalShortcut(
	command: string,
	...keys: (readonly string[])[]
): ShortcutDefinition {
	return shortcut("terminal", command, ...keys);
}

/** ⌘1…⌘9 pick a Space by its place in the tab strip (DesktopBar). */
const SWITCH_DESKTOP_MODIFIERS = ["⌘"] as const;
const SWITCH_DESKTOP_POSITIONS = 9;

/** The keys that switch to the Space at a 1-based tab-strip position, in the
 * Shortcuts page's notation: ⌘3 for the third tab. Undefined past the range. */
export function switchDesktopKeys(position: number): readonly string[] | undefined {
	if (!Number.isInteger(position)) return undefined;
	if (position < 1 || position > SWITCH_DESKTOP_POSITIONS) return undefined;
	return [...SWITCH_DESKTOP_MODIFIERS, String(position)];
}

const SHORTCUT_DEFINITIONS = Object.freeze({
	"native-search": appShortcut("common.unifiedSearch", ["⌘", "P"]),
	"quick-dispatch": appShortcut("work.new.title", ["⌘", "N"]),
	"toggle-dictation": appShortcut("agents.chat.dictation.start", ["⌘", "⇧", "M"]),
	"toggle-sidebar": appShortcut("settings.shortcuts.cmd.toggleSidebar", [
		"⌘",
		"S",
	]),
	"open-settings": appShortcut("common.openSettings", ["⌘", ","]),
	"close-pane": appShortcut("settings.shortcuts.cmd.closePane", ["⌘", "W"]),
	"new-desktop": appShortcut("common.newDesktop", ["⌘", "⇧", "T"]),
	"switch-desktop": appShortcut(
		"settings.shortcuts.cmd.switchDesktop",
		[...SWITCH_DESKTOP_MODIFIERS, "1"],
		["…"],
		[...SWITCH_DESKTOP_MODIFIERS, String(SWITCH_DESKTOP_POSITIONS)],
	),
	"focus-pane-previous": appShortcut(
		"workspace.titleBar.historyBack",
		["⌘", "["],
	),
	"focus-pane-next": appShortcut("workspace.titleBar.historyForward", [
		"⌘",
		"]",
	]),
	// ⇧ because the chord matcher reads Ctrl as ⌘, and a bare Ctrl+J is the
	// newline agent CLIs take in the very terminals this walks between.
	"go-to-next-up": appShortcut("settings.shortcuts.cmd.goToNextUp", [
		"⌘",
		"⇧",
		"J",
	]),
	"move-pinned-up": appShortcut("settings.shortcuts.cmd.movePinnedUp", [
		"⌥",
		"↑",
	]),
	"move-pinned-down": appShortcut("settings.shortcuts.cmd.movePinnedDown", [
		"⌥",
		"↓",
	]),
	"split-right": appShortcut("settings.shortcuts.cmd.splitRight", ["⌘", "D"]),
	"split-below": appShortcut("settings.shortcuts.cmd.splitBelow", [
		"⌘",
		"⇧",
		"D",
	]),
	// ⌘⇧B, not an ⌥ chord: on macOS ⌥ rewrites event.key for symbols (⌥=
	// arrives as ≠), and the chord matcher reads the physical key for letters only.
	"balance-panes": appShortcut("workspace.desktopBar.balancePanes", [
		"⌘",
		"⇧",
		"B",
	]),
	"focus-pane-left": appShortcut("settings.shortcuts.cmd.focusPaneLeft", [
		"⌥",
		"⌘",
		"←",
	]),
	"focus-pane-right": appShortcut("settings.shortcuts.cmd.focusPaneRight", [
		"⌥",
		"⌘",
		"→",
	]),
	"focus-pane-up": appShortcut("settings.shortcuts.cmd.focusPaneUp", [
		"⌥",
		"⌘",
		"↑",
	]),
	"focus-pane-down": appShortcut("settings.shortcuts.cmd.focusPaneDown", [
		"⌥",
		"⌘",
		"↓",
	]),
	// ⌘ is Ctrl outside macOS (Ctrl+Shift+Enter). paneShortcuts consumes the
	// chord in capture, so a focused terminal or agent TUI never receives it.
	"toggle-maximize-pane": appShortcut(
		"settings.shortcuts.cmd.toggleMaximizePane",
		["⌘", "⇧", "↵"],
	),
	"undo-pane-move": appShortcut("settings.shortcuts.cmd.undoPaneMove", [
		"⌘",
		"Z",
	]),
	"font-inc": appShortcut("settings.shortcuts.cmd.fontIncrease", ["⌘", "+"]),
	"font-dec": appShortcut("settings.shortcuts.cmd.fontDecrease", ["⌘", "−"]),
	"font-reset": appShortcut("settings.shortcuts.cmd.fontReset", ["⌘", "0"]),
	"pinpoint-self": appShortcut("settings.shortcuts.cmd.pinpointSelf", [
		"⌥",
		"⇧",
		"D",
	]),
	"pinpoint-browser": appShortcut("settings.shortcuts.cmd.pinpointBrowser", [
		"⌥",
		"⇧",
		"B",
	]),
	"send-feedback": appShortcut("feedback.command", ["⌘", "⇧", "/"]),
	"term-copy": terminalShortcut("settings.shortcuts.cmd.termCopy", ["⌘", "C"]),
	"term-kill-line": terminalShortcut("settings.shortcuts.cmd.termKillLine", [
		"⌘",
		"⌫",
	]),
	"term-bol": terminalShortcut("settings.shortcuts.cmd.termLineStart", [
		"⌘",
		"←",
	]),
	"term-eol": terminalShortcut("settings.shortcuts.cmd.termLineEnd", [
		"⌘",
		"→",
	]),
	"term-kill-word": terminalShortcut("settings.shortcuts.cmd.termKillWord", [
		"⌥",
		"⌫",
	]),
	// ⌘F on macOS; Ctrl+Shift+F elsewhere so the shell keeps Ctrl+F
	// (lib/terminal/interaction/terminalFind).
	"term-find": terminalShortcut("settings.shortcuts.cmd.termFind", ["⌘", "F"]),
} satisfies Record<string, ShortcutDefinition>);

export type ShortcutId = keyof typeof SHORTCUT_DEFINITIONS;

interface ShortcutGroupDefinition {
	group: string;
	items: readonly ShortcutId[];
}

const SHORTCUT_GROUPS = [
	{
		group: "settings.shortcuts.group.global",
		items: [
			"native-search",
			"quick-dispatch",
			"open-settings",
			"toggle-sidebar",
			"close-pane",
			"new-desktop",
			"switch-desktop",
			"focus-pane-previous",
			"focus-pane-next",
			"go-to-next-up",
			"move-pinned-up",
			"move-pinned-down",
			"split-right",
			"split-below",
			"balance-panes",
			"focus-pane-left",
			"focus-pane-right",
			"focus-pane-up",
			"focus-pane-down",
			"toggle-maximize-pane",
			"undo-pane-move",
			"send-feedback",
		],
	},
	{
		group: "settings.shortcuts.group.composer",
		items: ["toggle-dictation"],
	},
	{
		group: "settings.shortcuts.group.terminalDisplay",
		items: ["font-inc", "font-dec", "font-reset", "term-find"],
	},
	{
		group: "settings.shortcuts.group.pinpoint",
		items: ["pinpoint-self", "pinpoint-browser"],
	},
	{
		group: "settings.shortcuts.group.terminalEditing",
		items: [
			"term-copy",
			"term-kill-line",
			"term-bol",
			"term-eol",
			"term-kill-word",
		],
	},
] as const satisfies readonly ShortcutGroupDefinition[];

export function shortcutDefinition(id: string): ShortcutDefinition | undefined {
	const definition = SHORTCUT_DEFINITIONS[id as ShortcutId] as
		| ShortcutDefinition
		| undefined;
	return definition && Array.isArray(definition.keys) ? definition : undefined;
}

/** Settings projection. Copy is resolved by the rendering surface so a
 * language change never freezes translated strings at module scope. */
export function shortcutGroups(): { group: string; items: Shortcut[] }[] {
	return SHORTCUT_GROUPS.map((group) => ({
		group: group.group,
		items: group.items.map((id) => ({ id, ...SHORTCUT_DEFINITIONS[id] })),
	}));
}

export function allShortcuts(): Shortcut[] {
	return shortcutGroups().flatMap((group) => group.items);
}
