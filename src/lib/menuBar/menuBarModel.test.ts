import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import type { MenuBarRow } from "@/lib/ipc/menuBar";
import {
	type MenuBarConversation,
	type MenuBarFacts,
	menuBarCopy,
	menuBarModel,
	menuBarWorkRows,
	unreadAsCounted,
} from "@/lib/menuBar/menuBarModel";
import { pictureKey } from "@/lib/menuBar/menuBarPictures";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { type WorkConversationRow, workConversationList } from "@/lib/work/conversationList";
import { noChoices, type WorkListChoices } from "@/lib/work/workSections";

const row = (name: string, more: Partial<MenuBarConversation> = {}): MenuBarConversation => ({
	key: `local\n${name}`,
	name,
	computer: "This computer",
	provider: "claude",
	waits: false,
	...more,
});

const facts = (more: Partial<MenuBarFacts> = {}): MenuBarFacts => ({
	rows: [],
	waiting: 0,
	count: 0,
	unreadChannels: 0,
	look: { platform: "macos", dark: false, pixelRatio: 2 },
	copy: menuBarCopy(),
	...more,
});

const items = (rows: readonly MenuBarRow[]) => rows.flatMap((each) => (each.kind === "item" ? [each] : []));
const texts = (rows: readonly MenuBarRow[]) => rows.map((each) => (each.kind === "item" ? each.text : "—"));

/** The rows below the list, the same in every menu. */
const APP_ROWS = ["—", t("app.menuBar.open"), t("app.menuBar.settings"), "—", t("app.menuBar.quit")];

describe("menuBarModel", () => {
	it("lists Work's rows in Work's order, the avatar marked on those that wait", () => {
		const model = menuBarModel(
			facts({
				rows: [row("lead-agents", { waits: true }), row("release-notes", { provider: "codex" })],
				waiting: 1,
				count: 1,
			}),
		);
		expect(texts(model.native.items)).toEqual(["lead-agents", "release-notes", ...APP_ROWS]);
		const [lead, notes] = items(model.native.items);
		expect(lead.picture).toBe(
			pictureKey({ kind: "avatar", glyph: "shape:claude", waits: true, dark: false, size: 36 }),
		);
		expect(notes.picture).toBe(
			pictureKey({ kind: "avatar", glyph: "shape:codex", waits: false, dark: false, size: 36 }),
		);
		// Every picture a row or the icon names is in the model, and no other.
		const named = [model.native.icon, ...items(model.native.items).map((each) => each.picture)];
		expect(Object.keys(model.pictures).sort()).toEqual([...new Set(named)].sort());
	});

	it("lists eight at most and points to the rest that wait in Work", () => {
		const rows = Array.from({ length: 12 }, (_, index) => row(`agent-${index}`, { waits: index < 10 }));
		const model = menuBarModel(facts({ rows, waiting: 10, count: 10 }));
		expect(texts(model.native.items)).toEqual([
			...rows.slice(0, 8).map((each) => each.name),
			t("app.menuBar.more", { count: 2 }),
			...APP_ROWS,
		]);
		expect(model.targets.more).toEqual({ kind: "work" });
	});

	it("has no way to the rest when only resting rows are left out", () => {
		const rows = Array.from({ length: 12 }, (_, index) => row(`agent-${index}`, { waits: index < 3 }));
		const model = menuBarModel(facts({ rows, waiting: 3, count: 3 }));
		expect(texts(model.native.items)).toEqual([...rows.slice(0, 8).map((each) => each.name), ...APP_ROWS]);
	});

	it("shows Channels only while it has unread, with the waiting mark", () => {
		const quiet = menuBarModel(facts({ rows: [row("lead")] }));
		expect(texts(quiet.native.items)).not.toContain(t("team.title"));
		const unread = menuBarModel(facts({ rows: [row("lead")], unreadChannels: 2, count: 2 }));
		expect(texts(unread.native.items)).toEqual(["lead", t("team.title"), ...APP_ROWS]);
		expect(items(unread.native.items).find((each) => each.id === "channels")?.picture).toBe(
			pictureKey({ kind: "avatar", glyph: "hash", waits: true, dark: false, size: 36 }),
		);
		expect(unread.targets.channels).toEqual({ kind: "channels" });
	});

	it("says there is nothing yet, in a row that can't be chosen", () => {
		const model = menuBarModel(facts());
		expect(texts(model.native.items)).toEqual([t("app.menuBar.empty"), ...APP_ROWS]);
		const [empty] = items(model.native.items);
		expect(empty.enabled).toBe(false);
		expect(model.targets[empty.id]).toBeUndefined();
	});

	it("leaves Quit to the native side under its fixed id", () => {
		const model = menuBarModel(facts({ rows: [row("lead")] }));
		const listed = items(model.native.items);
		const quit = listed[listed.length - 1];
		expect(quit).toMatchObject({ id: "quit", text: t("app.menuBar.quit") });
		expect(model.targets.quit).toBeUndefined();
		expect(model.targets.open).toEqual({ kind: "open" });
		expect(model.targets.settings).toEqual({ kind: "settings" });
	});

	it("lines the rows without an avatar up with the names", () => {
		const model = menuBarModel(facts({ rows: [row("lead")] }));
		const blank = pictureKey({ kind: "blank", size: 36 });
		expect(
			items(model.native.items)
				.filter((each) => !each.id.startsWith("conversation:"))
				.map((each) => each.picture),
		).toEqual([blank, blank, blank]);
	});

	it("opens a row's conversation where its backend keeps it, else its Work row", () => {
		const place = { organization: "org-1", conversation: "dm-lead" };
		const model = menuBarModel(
			facts({ rows: [row("lead", { place, agentId: "lead" }), row("worker", { agentId: "worker" })] }),
		);
		const [lead, worker] = items(model.native.items);
		expect(model.targets[lead.id]).toEqual({ kind: "conversation", key: "local\nlead", place, agentId: "lead" });
		expect(model.targets[worker.id]).toEqual({ kind: "conversation", key: "local\nworker", agentId: "worker" });
		expect(lead.id).not.toBe(worker.id);
	});

	it("adds the computer only where two rows of one name run on different computers", () => {
		const model = menuBarModel(
			facts({
				rows: [
					row("dure lead", { key: "local\na" }),
					row("dure lead", { key: "build\nb", computer: "Build server" }),
					row("docs", { key: "build\nc", computer: "Build server" }),
				],
			}),
		);
		expect(texts(model.native.items).slice(0, 3)).toEqual([
			t("app.menuBar.rowDetail", { name: "dure lead", detail: "This computer" }),
			t("app.menuBar.rowDetail", { name: "dure lead", detail: "Build server" }),
			"docs",
		]);
	});

	it("names every row once, also two of Work's rows with one key", () => {
		const place = { organization: "org-1", conversation: "dm-2" };
		const model = menuBarModel(
			facts({ rows: [row("lead"), row("lead", { place }), row("lead")], unreadChannels: 1, waiting: 9 }),
		);
		const ids = items(model.native.items).map((each) => each.id);
		expect(new Set(ids).size).toBe(ids.length);
		const [first, second] = ids;
		expect(model.targets[first]).toEqual({ kind: "conversation", key: "local\nlead" });
		expect(model.targets[second]).toEqual({ kind: "conversation", key: "local\nlead", place });
	});

	it("cuts a long name to end in an ellipsis and keeps the computer whole", () => {
		const long = `${"a".repeat(30)} ${"b".repeat(30)}`;
		const model = menuBarModel(
			facts({
				rows: [
					row(long, { key: "local\na" }),
					row(long, { key: "build\nb", computer: "Build server" }),
					row("x".repeat(48), { key: "local\nc" }),
				],
			}),
		);
		const cut = `${"a".repeat(30)} ${"b".repeat(16)}…`;
		expect(Array.from(cut)).toHaveLength(48);
		expect(texts(model.native.items).slice(0, 3)).toEqual([
			t("app.menuBar.rowDetail", { name: cut, detail: "This computer" }),
			t("app.menuBar.rowDetail", { name: cut, detail: "Build server" }),
			"x".repeat(48),
		]);
	});

	it("tells apart two names that read the same once cut", () => {
		const stem = "c".repeat(47);
		const model = menuBarModel(
			facts({
				rows: [
					row(`${stem}-one`, { key: "local\na" }),
					row(`${stem}-two`, { key: "build\nb", computer: "Build server" }),
				],
			}),
		);
		expect(texts(model.native.items).slice(0, 2)).toEqual([
			t("app.menuBar.rowDetail", { name: `${stem}…`, detail: "This computer" }),
			t("app.menuBar.rowDetail", { name: `${stem}…`, detail: "Build server" }),
		]);
	});

	it("cuts no character in two", () => {
		const model = menuBarModel(facts({ rows: [row("😀".repeat(60))] }));
		expect(texts(model.native.items)[0]).toBe(`${"😀".repeat(47)}…`);
	});

	it("puts the number beside the macOS icon, up to 99+, and nothing at zero", () => {
		const title = (count: number) => menuBarModel(facts({ count })).native.title;
		expect([title(0), title(2), title(99), title(100)]).toEqual([null, "2", "99", "99+"]);
		const model = menuBarModel(facts({ count: 3 }));
		expect(model.native).toMatchObject({
			icon: pictureKey({ kind: "mark", size: 36 }),
			iconTemplate: true,
			tooltip: t("app.menuBar.waiting", { count: 3 }),
		});
		expect(menuBarModel(facts()).native.tooltip).toBe("Dure");
	});

	it("draws the number into the tray icon on Windows and Linux, the dot alone where it is small", () => {
		const tray = (platform: "windows" | "linux", pixelRatio: number, count: number) =>
			menuBarModel(facts({ count, look: { platform, dark: true, pixelRatio } })).native;
		expect(tray("windows", 1, 3)).toMatchObject({
			icon: pictureKey({ kind: "tray", badge: "dot", size: 16 }),
			iconTemplate: false,
			title: null,
			tooltip: t("app.menuBar.waiting", { count: 3 }),
		});
		expect(tray("linux", 1.5, 3).icon).toBe(pictureKey({ kind: "tray", badge: "3", size: 24 }));
		expect(tray("windows", 2, 12).icon).toBe(pictureKey({ kind: "tray", badge: "9+", size: 32 }));
		expect(tray("windows", 2, 0).icon).toBe(pictureKey({ kind: "tray", badge: "none", size: 32 }));
	});

	it("draws the avatars for the menus' look at the screen's scale off macOS", () => {
		const model = menuBarModel(
			facts({ rows: [row("lead", { waits: true })], look: { platform: "windows", dark: true, pixelRatio: 1.25 } }),
		);
		expect(items(model.native.items)[0].picture).toBe(
			pictureKey({ kind: "avatar", glyph: "shape:claude", waits: true, dark: true, size: 20 }),
		);
	});
});

describe("unreadAsCounted", () => {
	const direct = (agentId: string, more: Partial<DirectConversation> & { profile?: string } = {}): DirectConversation => {
		const { profile = "local", ...rest } = more;
		return {
			conversation: `dm-${agentId}`,
			kind: "dm",
			with: [
				{ principal: "p-person", kind: "person" },
				{ principal: `p-${agentId}`, kind: "agent", agentId },
			],
			newest: { seq: 1, atMs: 1, author: `p-${agentId}`, text: "hello", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			key: `${profile} dm-${agentId}`,
			source: { profile },
			notSent: false,
			...rest,
		};
	};
	const waiting = (directs: readonly DirectConversation[]) =>
		workConversationList([], directs)
			.rows.filter((each) => each.waits)
			.map((each) => each.key);

	it("marks words that came while the list rested, the row's own count kept", () => {
		const counted = unreadAsCounted([direct("lead"), direct("ray", { unread: 3 })], ["lead", "ray"]);
		expect(counted.map((each) => each.unread)).toEqual([1, 3]);
		expect(waiting(counted)).toEqual(["local\nlead", "local\nray"]);
	});

	it("takes the mark off words read elsewhere while the list rested", () => {
		const counted = unreadAsCounted([direct("lead", { unread: 2 })], []);
		expect(counted[0].unread).toBe(0);
		expect(waiting(counted)).toEqual([]);
	});

	it("leaves a server's conversations as the list last read them", () => {
		const server = direct("lead", { profile: "build", source: { profile: "build", server: "Build server" }, unread: 2 });
		const quiet = direct("ray", { profile: "build", source: { profile: "build", server: "Build server" } });
		const counted = unreadAsCounted([server, quiet], ["ray"]);
		expect(counted[0]).toBe(server);
		expect(counted[1]).toBe(quiet);
	});

	it("keeps the mark of a question still open", () => {
		const counted = unreadAsCounted([direct("lead", { unread: 1, asking: 1 })], []);
		expect(counted[0]).toMatchObject({ unread: 0, asking: 1 });
		expect(waiting(counted)).toEqual(["local\nlead"]);
	});

	it("orders the rows it marks as the list orders those that wait", () => {
		const older = direct("lead", { newest: { seq: 1, atMs: 1, author: "p-lead", text: "a", files: 0 } });
		const newer = direct("ray", { newest: { seq: 1, atMs: 2, author: "p-ray", text: "b", files: 0 } });
		expect(workConversationList([], unreadAsCounted([newer, older], ["lead"])).rows.map((each) => each.key)).toEqual([
			"local\nlead",
			"local\nray",
		]);
	});
});

describe("menuBarWorkRows", () => {
	const listed = (key: string, more: Partial<WorkConversationRow> = {}): WorkConversationRow => ({
		key,
		waits: false,
		...more,
	});
	const order = (rows: WorkConversationRow[], choices: WorkListChoices = noChoices, startedKey?: string) =>
		menuBarWorkRows({ rows, every: rows }, choices, () => undefined, startedKey).map(
			({ row, waits }) => `${row.key}${waits ? " waits" : ""}`,
		);

	it("lists what waits first, as Work shows it at its top", () => {
		// Work's list puts a pinned row before one that waits; Work's screen
		// shows what waits at its top.
		const rows = [listed("pinned"), listed("asks", { waits: true }), listed("rests")];
		expect(order(rows)).toEqual(["asks waits", "pinned", "rests"]);
	});

	it("leaves out the rows the person hid, and marks those they marked unread", () => {
		const rows = [listed("kept"), listed("hidden"), listed("marked")];
		const choices = { ...noChoices, hidden: { hidden: "no-message" }, unread: { marked: "no-message" } };
		expect(order(rows, choices)).toEqual(["marked waits", "kept"]);
	});

	it("lists the conversation New has just started before all", () => {
		const rows = [listed("asks", { waits: true }), listed("new")];
		expect(order(rows, noChoices, "new")).toEqual(["new", "asks waits"]);
	});
});
