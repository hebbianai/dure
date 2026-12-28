import { describe, expect, it } from "vitest";
import {
	type AppCommandContext,
	appCommandApplies,
	appCommandSpaceTargets,
	appCommandViewTargets,
	appCommands,
} from "@/lib/commands/appCommands";
import { t } from "@/lib/i18n";
import { rankNativeSearchItems } from "@/lib/search/nativeSearch";
import { appCommandSearchItems } from "@/lib/search/nativeSearchAppCommands";
import { resolveShortcuts } from "@/lib/settings/shortcutBindings";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { allShortcuts } from "@/lib/settings/settingsShortcuts";

const SPACES = [
	{ id: "desk-main", name: "Main" },
	{ id: "desk-api", name: "api-server" },
	{ id: "desk-plan", name: "planner" },
];

const EVERYTHING: AppCommandContext = {
	spaces: SPACES,
	activeSpaceId: "desk-main",
	hasActivePane: true,
	canBalancePanes: true,
	canUndoPaneMove: true,
	hasNextUp: true,
	devBuild: true,
	proInterface: true,
	views: [
		{ key: "work", name: "Work", keywords: ["work"] },
		{ key: "spaces", name: "Spaces", keywords: ["spaces"] },
		{ key: "files", name: "Files", keywords: ["files", "folders"] },
		{ key: "github", name: "Source Control", keywords: ["source control", "git"] },
		{ key: '["dure.github","dure.github.views","dure.github.issues"]', name: "GitHub", keywords: ["GitHub"] },
	],
	shownView: "spaces",
	sshHosts: [
		{ id: "host-prod", name: "prod", address: "ubuntu@prod.example.com:22" },
		{ id: "host-dev", name: "dev-box", address: "me@10.0.0.5:2222" },
	],
};

const NOTHING: AppCommandContext = {
	spaces: [SPACES[0]],
	activeSpaceId: "desk-main",
	hasActivePane: false,
	canBalancePanes: false,
	canUndoPaneMove: false,
	hasNextUp: false,
	devBuild: false,
	proInterface: false,
	views: [],
	shownView: null,
	sshHosts: [],
};

function itemFor(id: string, context = EVERYTHING, overrides = {}) {
	return appCommandSearchItems(context, overrides).find(
		(item) => item.id === `command:app:${id}`,
	);
}

function spaceRows(context = EVERYTHING) {
	return appCommandSearchItems(context, {}).filter((item) =>
		item.id.startsWith("command:app:switch-desktop:"),
	);
}

describe("app command registry", () => {
	it("has one entry per command id", () => {
		const ids = appCommands().map((command) => command.id);
		expect(new Set(ids).size).toBe(ids.length);
	});

	it("lists every shortcut on the Shortcuts page, with that page's keys", () => {
		const resolved = resolveShortcuts({});
		expect(resolved.length).toBeGreaterThan(0);
		for (const shortcut of resolved) {
			if (shortcut.id === "switch-desktop") {
				// The range is listed once per Space, each row with its own step.
				expect(spaceRows().map((item) => item.shortcut)).toEqual([
					[["Ctrl", "2"]],
					[["Ctrl", "3"]],
				]);
				continue;
			}
			expect(itemFor(shortcut.id)?.shortcut).toEqual(shortcut.keys);
		}
	});

	it("follows a remapped shortcut and drops a cleared one", () => {
		const remapped = {
			"split-right": { mod: true, shift: false, alt: true, key: "r" },
		};
		expect(itemFor("split-right", EVERYTHING, remapped)?.shortcut).toEqual([
			["Ctrl", "Alt", "R"],
		]);
		setDesktopPlatform("macos");
		expect(itemFor("split-right", EVERYTHING, remapped)?.shortcut).toEqual([
			["⌘", "⌥", "R"],
		]);
		expect(
			itemFor("split-right", EVERYTHING, { "split-right": null })?.shortcut,
		).toBeUndefined();
	});

	it("gives menu-only commands no shortcut", () => {
		const shortcutIds = new Set(allShortcuts().map(({ id }) => id));
		const menuOnly = appCommands().filter(({ id }) => !shortcutIds.has(id));
		expect(menuOnly.map(({ id }) => id)).toContain("new-terminal");
		for (const command of menuOnly) {
			expect(itemFor(command.id)?.shortcut).toBeUndefined();
		}
	});
});

describe("app command context", () => {
	it("hides commands with nothing to act on", () => {
		for (const id of [
			"close-pane",
			"split-right",
			"balance-panes",
			"undo-pane-move",
			"go-to-next-up",
			"pinpoint-self",
			"pinpoint-browser",
		]) {
			expect(itemFor(id, EVERYTHING), id).toBeDefined();
			expect(itemFor(id, NOTHING), id).toBeUndefined();
		}
	});

	it("keeps context-free commands in an empty app", () => {
		for (const id of ["new-terminal", "open-settings", "new-desktop"]) {
			expect(itemFor(id, NOTHING), id).toBeDefined();
		}
	});

	it("scopes each pane requirement to its own fact", () => {
		const balance = appCommands().find(({ id }) => id === "balance-panes");
		expect(balance).toBeDefined();
		if (!balance) return;
		expect(
			appCommandApplies(balance, { ...EVERYTHING, canBalancePanes: false }),
		).toBe(false);
		expect(
			appCommandApplies(balance, { ...NOTHING, canBalancePanes: true }),
		).toBe(true);
	});

	it("lists keyboard-only commands without a runnable action", () => {
		for (const id of ["term-kill-line", "native-search", "toggle-dictation"]) {
			expect(itemFor(id, NOTHING)?.action, id).toEqual({ type: "unavailable" });
		}
		expect(itemFor("new-terminal")?.action).toEqual({
			type: "app-command",
			command: "new-terminal",
		});
	});
});

function viewRows(context = EVERYTHING) {
	return appCommandSearchItems(context, {}).filter((item) =>
		item.id.startsWith("command:app:open-view:"),
	);
}

describe("view commands (#2847)", () => {
	it("opens every view the window can open but the one on screen, in its order", () => {
		const rows = viewRows();
		expect(rows.map(({ title }) => title)).toEqual(
			["Work", "Files", "Source Control", "GitHub"].map((name) =>
				t("search.appCommand.showView", { name }),
			),
		);
		expect(rows[1]?.action).toEqual({
			type: "app-command",
			command: "open-view",
			view: "files",
		});
	});

	it("offers the view on screen once the sidebar is folded", () => {
		expect(
			appCommandViewTargets({ ...EVERYTHING, shownView: null }).map(({ key }) => key),
		).toContain("spaces");
	});

	it("offers no view the window cannot open", () => {
		expect(viewRows(NOTHING)).toEqual([]);
	});

	it("finds a view by its English words under any UI language", () => {
		const files = viewRows().find(
			(row) => row.id === "command:app:open-view:files",
		);
		expect(files?.keywords).toEqual(
			expect.arrayContaining(["files", "folders"]),
		);
	});
});

function sshHostRows(context = EVERYTHING) {
	return appCommandSearchItems(context, {}).filter((item) =>
		item.id.startsWith("command:app:open-ssh-terminal:"),
	);
}

describe("SSH host terminal commands (#4620)", () => {
	it("offers one Open SSH terminal command per registered SSH host", () => {
		const rows = sshHostRows();
		expect(rows.map(({ title }) => title)).toEqual([
			t("search.appCommand.openSshTerminal", { name: "prod" }),
			t("search.appCommand.openSshTerminal", { name: "dev-box" }),
		]);
		expect(rows.map(({ detail }) => detail)).toEqual([
			"ubuntu@prod.example.com:22",
			"me@10.0.0.5:2222",
		]);
		expect(rows.map(({ action }) => action)).toEqual([
			{
				type: "app-command",
				command: "open-ssh-terminal",
				hostId: "host-prod",
			},
			{
				type: "app-command",
				command: "open-ssh-terminal",
				hostId: "host-dev",
			},
		]);
	});

	it("offers no SSH terminal host commands when no SSH hosts are registered", () => {
		expect(sshHostRows(NOTHING)).toEqual([]);
	});
});

describe("Space commands", () => {
	it("offers a switch to every other Space, in tab-strip order", () => {
		const rows = spaceRows();
		expect(rows.map(({ title }) => title)).toEqual([
			t("search.appCommand.switchToSpace", { name: "api-server" }),
			t("search.appCommand.switchToSpace", { name: "planner" }),
		]);
		expect(rows.map(({ action }) => action)).toEqual([
			{ type: "app-command", command: "switch-desktop", spaceId: "desk-api" },
			{ type: "app-command", command: "switch-desktop", spaceId: "desk-plan" },
		]);
	});

	it("keeps each Space's ⌘n when the active Space is not first", () => {
		const rows = spaceRows({ ...EVERYTHING, activeSpaceId: "desk-api" });
		expect(
			rows.map(({ action, shortcut }) => [
				action.type === "app-command" && "spaceId" in action
					? action.spaceId
					: undefined,
				shortcut,
			]),
		).toEqual([
			["desk-main", [["Ctrl", "1"]]],
			["desk-plan", [["Ctrl", "3"]]],
		]);
		setDesktopPlatform("macos");
		expect(
			spaceRows({ ...EVERYTHING, activeSpaceId: "desk-api" }).map(
				({ shortcut }) => shortcut,
			),
		).toEqual([[["⌘", "1"]], [["⌘", "3"]]]);
	});

	it("has no Space to switch to in a one-Space app", () => {
		expect(spaceRows(NOTHING)).toEqual([]);
	});

	it("lists Spaces past the ninth without keys", () => {
		const spaces = Array.from({ length: 11 }, (_, index) => ({
			id: `desk-${index + 1}`,
			name: `Space ${index + 1}`,
		}));
		const rows = spaceRows({ ...EVERYTHING, spaces, activeSpaceId: "desk-1" });
		expect(rows.map(({ shortcut }) => shortcut?.[0]?.[1])).toEqual([
			"2",
			"3",
			"4",
			"5",
			"6",
			"7",
			"8",
			"9",
			undefined,
			undefined,
		]);
	});

	it("counts a target's position across the whole strip", () => {
		const targets = appCommandSpaceTargets(EVERYTHING);
		expect(targets.map(({ space, position }) => [space.id, position])).toEqual([
			["desk-api", 2],
			["desk-plan", 3],
		]);
	});
});

describe("app command matching", () => {
	const items = appCommandSearchItems(EVERYTHING, {});
	const firstId = (query: string) => rankNativeSearchItems(items, query)[0]?.id;

	it("finds a command by an abbreviation of its name", () => {
		expect(firstId("> splr")).toBe("command:app:split-right");
	});

	it("finds a command by its English id under any UI language", () => {
		expect(firstId("> toggle sidebar")).toBe("command:app:toggle-sidebar");
	});

	it("finds a command by a keyword that is not in its title", () => {
		expect(
			rankNativeSearchItems(items, "> equalize").map(({ id }) => id),
		).toContain("command:app:balance-panes");
	});

	it("finds a view off the rail by its name", () => {
		expect(firstId("> files")).toBe("command:app:open-view:files");
		expect(
			rankNativeSearchItems(items, "> source control").map(({ id }) => id),
		).toContain("command:app:open-view:github");
		expect(firstId("> github")).toBe(
			'command:app:open-view:["dure.github","dure.github.views","dure.github.issues"]',
		);
	});

	it("finds a Space by its name", () => {
		expect(firstId("> plan")).toBe("command:app:switch-desktop:desk-plan");
		expect(firstId("> switch api")).toBe("command:app:switch-desktop:desk-api");
	});

	it("finds an SSH host terminal command by host name or address", () => {
		expect(firstId("> prod")).toBe("command:app:open-ssh-terminal:host-prod");
		expect(firstId("> ssh dev-box")).toBe(
			"command:app:open-ssh-terminal:host-dev",
		);
		expect(firstId("> 10.0.0.5")).toBe("command:app:open-ssh-terminal:host-dev");
	});

	it("does not start the list on a row Enter cannot run", () => {
		const scoped = rankNativeSearchItems(items, ">", 200);
		expect(scoped[0]?.action.type).toBe("app-command");
		const firstUnavailable = scoped.findIndex(
			({ action }) => action.type === "unavailable",
		);
		expect(
			scoped.slice(firstUnavailable).every(
				({ action }) => action.type === "unavailable",
			),
		).toBe(true);
	});

	it("scopes to commands with the > prefix and returns all of them", () => {
		const scoped = rankNativeSearchItems(items, ">", 200);
		expect(scoped).toHaveLength(items.length);
		expect(scoped.every(({ kind }) => kind === "command")).toBe(true);
	});
});
