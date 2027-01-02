// The app's command registry: what can be asked for by name, when it applies,
// and whether the palette can run it. Title and keys of a shortcut command
// stay in settingsShortcuts, the table the Shortcuts page reads, so the two
// surfaces cannot disagree on a name or a chord. This file adds only what that
// table has no place for. The Record below makes a new shortcut a compile
// error here until someone says how the palette treats it.

import {
	allShortcuts,
	type ShortcutId,
	switchDesktopKeys,
} from "@/lib/settings/settingsShortcuts";

/** A Space a command can act on, as the tab strip names it. */
interface AppCommandSpace {
	readonly id: string;
	readonly name: string;
}

/** A sidebar view the palette can open: one of the rail's, or a plugin's. */
interface AppCommandView {
	/** A rail view's id, or a plugin view's container key. */
	readonly key: string;
	readonly name: string;
	/** English words search finds it by under any UI language. */
	readonly keywords: readonly string[];
}

/** A registered SSH host the palette can open a terminal on. */
interface AppCommandSshHost {
	readonly id: string;
	readonly name: string;
	readonly address: string;
}

/** What the app looks like at the moment the palette opens. */
export interface AppCommandContext {
	/** The Spaces the tab strip shows, in its order (desktopStripTabs). */
	readonly spaces: readonly AppCommandSpace[];
	readonly activeSpaceId: string;
	readonly hasActivePane: boolean;
	readonly canBalancePanes: boolean;
	readonly canUndoPaneMove: boolean;
	readonly hasNextUp: boolean;
	/** Pinpointing Dure's own UI needs source locations only dev builds carry. */
	readonly devBuild: boolean;
	/** The views this window can open, on the rail or not, in its order
	 * (lib/sidebar/railViews), then the plugin views the person can see. */
	readonly views: readonly AppCommandView[];
	/** The key of the view on screen now, while the sidebar is open. */
	readonly shownView: string | null;
	/** Registered SSH hosts the person can open a remote terminal on. */
	readonly sshHosts: readonly AppCommandSshHost[];
}

type Applies = (context: AppCommandContext) => boolean;

const hasActivePane: Applies = (context) => context.hasActivePane;

/** Why a listed command cannot be run from the palette itself.
 * - keyboard-only: it acts on the focused input.
 * - already-open: it opens the palette. */
export type AppCommandUnavailable = "keyboard-only" | "already-open";

interface AppCommandBehavior {
	/** Extra search terms. The title and the id are always searchable. */
	readonly keywords?: readonly string[];
	/** Hides the command when it would have nothing to act on. */
	readonly applies?: Applies;
	readonly unavailable?: AppCommandUnavailable;
	/** Acts on one Space. The palette offers it once per Space it could act
	 * on, and the request names that Space. */
	readonly perSpace?: AppCommandPerSpace;
	/** Acts on one sidebar view. The palette offers it once per view it could
	 * open, titled with the view's `{name}`, and the request names that view. */
	readonly perView?: true;
	/** Acts on one registered SSH host. The palette offers it once per host,
	 * titled with the host's `{name}`, and the request names that host. */
	readonly perSshHost?: true;
}

interface AppCommandPerSpace {
	/** Message id of one Space's row; it is given the Space's `{name}`. */
	readonly title: string;
	/** The keys that run it on the Space at this 1-based tab-strip position. */
	readonly keys?: (position: number) => readonly string[] | undefined;
}

const KEYBOARD_ONLY = "keyboard-only" as const;

const SHORTCUT_COMMANDS = {
	"native-search": {
		keywords: ["palette", "command", "quick open", "search", "find"],
		unavailable: "already-open",
	},
	"quick-dispatch": { keywords: ["agent", "request", "new", "dispatch"] },
	"toggle-dictation": {
		keywords: ["microphone", "voice", "speech", "message"],
		unavailable: KEYBOARD_ONLY,
	},
	"toggle-sidebar": { keywords: ["hide", "show", "panel"] },
	"open-settings": { keywords: ["preferences"] },
	"close-pane": { keywords: ["tab"], applies: hasActivePane },
	"new-desktop": { keywords: ["desktop", "space", "workspace"] },
	"switch-desktop": {
		keywords: ["space", "workspace", "tab", "go"],
		perSpace: {
			title: "search.appCommand.switchToSpace",
			keys: switchDesktopKeys,
		},
	},
	"focus-pane-previous": { keywords: ["history", "back"], applies: hasActivePane },
	"focus-pane-next": { keywords: ["history", "forward"], applies: hasActivePane },
	"go-to-next-up": {
		keywords: ["waiting", "attention", "agent"],
		applies: (context) => context.hasNextUp,
	},
	"move-pinned-up": {
		keywords: ["pin", "reorder", "work", "order"],
		unavailable: KEYBOARD_ONLY,
	},
	"move-pinned-down": {
		keywords: ["pin", "reorder", "work", "order"],
		unavailable: KEYBOARD_ONLY,
	},
	"split-right": { keywords: ["vertical"], applies: hasActivePane },
	"split-below": { keywords: ["horizontal"], applies: hasActivePane },
	"balance-panes": {
		keywords: ["layout", "even", "equalize"],
		applies: (context) => context.canBalancePanes,
	},
	"focus-pane-left": { applies: hasActivePane },
	"focus-pane-right": { applies: hasActivePane },
	"focus-pane-up": { applies: hasActivePane },
	"focus-pane-down": { applies: hasActivePane },
	"toggle-maximize-pane": {
		keywords: ["zoom", "fullscreen", "restore"],
		applies: hasActivePane,
	},
	"undo-pane-move": {
		keywords: ["layout"],
		applies: (context) => context.canUndoPaneMove,
	},
	"font-inc": { keywords: ["zoom", "larger", "bigger"] },
	"font-dec": { keywords: ["zoom", "smaller"] },
	"font-reset": { keywords: ["zoom", "default"] },
	"pinpoint-self": {
		keywords: ["design", "inspect", "element"],
		applies: (context) => context.devBuild,
	},
	"pinpoint-browser": {
		keywords: ["design", "inspect", "element", "browser"],
	},
	"send-feedback": { keywords: ["bug", "report", "idea", "issue"] },
	"term-copy": { keywords: ["clipboard"], unavailable: KEYBOARD_ONLY },
	"term-kill-line": { keywords: ["delete", "clear"], unavailable: KEYBOARD_ONLY },
	"term-bol": { keywords: ["cursor", "home"], unavailable: KEYBOARD_ONLY },
	"term-eol": { keywords: ["cursor", "end"], unavailable: KEYBOARD_ONLY },
	"term-kill-word": { keywords: ["delete"], unavailable: KEYBOARD_ONLY },
	"term-find": { keywords: ["search", "scrollback"], unavailable: KEYBOARD_ONLY },
} as const satisfies Record<
	ShortcutId,
	Omit<AppCommandBehavior, "perView" | "perSshHost">
>;

/** Commands reached from a menu that have no shortcut. Their titles are not in
 * the shortcut table, so they are spelled here. */
const MENU_COMMANDS = {
	"new-terminal": {
		title: "search.appCommand.newTerminal",
		keywords: ["shell"],
	},
	"open-browser": {
		title: "common.openBrowser",
		keywords: ["web", "url", "pane"],
	},
	"open-mobile-simulator": {
		title: "panels.mobile.title",
		keywords: ["ios", "android", "phone", "device"],
	},
	"open-onboarding": {
		title: "common.openGettingStarted",
		keywords: ["guide", "start", "tutorial", "agent"],
	},
	"open-token-inspector": {
		title: "search.appCommand.openTokenInspector",
		keywords: ["design", "theme", "color"],
	},
	// Every view by name, including those off the rail (#2847).
	"open-view": {
		title: "search.appCommand.showView",
		keywords: ["view", "sidebar", "panel", "show"],
		perView: true,
	},
	// Every registered SSH host by name, reachable without an SSH sidebar tab (#4620).
	"open-ssh-terminal": {
		title: "search.appCommand.openSshTerminal",
		keywords: ["ssh", "terminal", "remote", "shell", "connect"],
		perSshHost: true,
	},
} as const satisfies Record<
	string,
	Omit<AppCommandBehavior, "perSpace"> & { readonly title: string }
>;

type MenuCommandId = keyof typeof MENU_COMMANDS;

type AppCommandId = ShortcutId | MenuCommandId;

type UnavailableCommandId = {
	[Id in keyof typeof SHORTCUT_COMMANDS]: (typeof SHORTCUT_COMMANDS)[Id] extends {
		unavailable: AppCommandUnavailable;
	}
		? Id
		: never;
}[keyof typeof SHORTCUT_COMMANDS];

/** Commands the palette can run. */
type RunnableAppCommandId = Exclude<AppCommandId, UnavailableCommandId>;

export type SpaceCommandId = {
	[Id in keyof typeof SHORTCUT_COMMANDS]: (typeof SHORTCUT_COMMANDS)[Id] extends {
		perSpace: AppCommandPerSpace;
	}
		? Id
		: never;
}[keyof typeof SHORTCUT_COMMANDS];

export type ViewCommandId = {
	[Id in MenuCommandId]: (typeof MENU_COMMANDS)[Id] extends { perView: true }
		? Id
		: never;
}[MenuCommandId];

export type SshHostCommandId = {
	[Id in MenuCommandId]: (typeof MENU_COMMANDS)[Id] extends { perSshHost: true }
		? Id
		: never;
}[MenuCommandId];

/** Commands the palette runs with nothing more than their id. */
export type PlainAppCommandId = Exclude<
	RunnableAppCommandId,
	SpaceCommandId | ViewCommandId | SshHostCommandId
>;

/** What the palette asks the runner to do: a command, plus the Space, view, or
 * SSH host it acts on when it acts on one. The runner's tables are keyed by
 * these ids. */
export type AppCommandRequest =
	| { readonly command: PlainAppCommandId }
	| { readonly command: SpaceCommandId; readonly spaceId: string }
	| { readonly command: ViewCommandId; readonly view: string }
	| { readonly command: SshHostCommandId; readonly hostId: string };

export interface AppCommand extends AppCommandBehavior {
	readonly id: AppCommandId;
	/** Semantic message id or canonical literal, resolved by the surface. */
	readonly title: string;
	/** Set when the Shortcuts page lists this command. */
	readonly shortcutId?: ShortcutId;
}

/** Every app command, in Shortcuts-page order and then the menu-only ones. */
export function appCommands(): AppCommand[] {
	const shortcutCommands = allShortcuts().map((shortcut): AppCommand => {
		const id = shortcut.id as ShortcutId;
		return {
			...SHORTCUT_COMMANDS[id],
			id,
			title: shortcut.command,
			shortcutId: id,
		};
	});
	const menuCommands = (Object.keys(MENU_COMMANDS) as MenuCommandId[]).map(
		(id): AppCommand => ({ ...MENU_COMMANDS[id], id }),
	);
	return [...shortcutCommands, ...menuCommands];
}

export function appCommandApplies(
	command: AppCommand,
	context: AppCommandContext,
): boolean {
	return command.applies?.(context) ?? true;
}

/** A Space a Space command is offered for, with its 1-based place in the tab
 * strip: the digit ⌘n counts by. */
interface AppCommandSpaceTarget {
	readonly space: AppCommandSpace;
	readonly position: number;
}

/** Every Space in the strip but the active one. Switching to the Space
 * already shown has nothing to act on. */
export function appCommandSpaceTargets(
	context: AppCommandContext,
): AppCommandSpaceTarget[] {
	return context.spaces.flatMap((space, index) =>
		space.id === context.activeSpaceId ? [] : [{ space, position: index + 1 }],
	);
}

/** Every view the window can open but the one on screen, which opening
 * again would not change. */
export function appCommandViewTargets(
	context: AppCommandContext,
): AppCommandView[] {
	return context.views.filter((view) => view.key !== context.shownView);
}

/** Every registered SSH host the palette can open a terminal on. */
export function appCommandSshHostTargets(
	context: AppCommandContext,
): readonly AppCommandSshHost[] {
	return context.sshHosts;
}
