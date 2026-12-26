import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import type { MenuBarRow } from "@/lib/ipc/menuBar";
import {
	type MenuBarConversation,
	type MenuBarFacts,
	menuBarCopy,
	menuBarModel,
} from "@/lib/menuBar/menuBarModel";
import { pictureKey } from "@/lib/menuBar/menuBarPictures";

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
	quickMessageShortcut: null,
	look: { platform: "macos", dark: false, pixelRatio: 2 },
	copy: menuBarCopy(),
	...more,
});

const items = (rows: readonly MenuBarRow[]) => rows.flatMap((each) => (each.kind === "item" ? [each] : []));
const texts = (rows: readonly MenuBarRow[]) => rows.map((each) => (each.kind === "item" ? each.text : "—"));

/** The rows below the list, the same in every menu. */
const APP_ROWS = [
	"—",
	t("app.menuBar.quickMessage"),
	t("app.menuBar.open"),
	t("app.menuBar.settings"),
	"—",
	t("app.menuBar.quit"),
];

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

	it("lists the schedules that wait below the conversations, with the waiting mark (#3460)", () => {
		const schedules = [{ scheduleId: "nightly", name: "Nightly review", provider: "codex" }];
		const model = menuBarModel(facts({ schedules, count: 1 }));
		expect(texts(model.native.items)).toEqual(["Nightly review", ...APP_ROWS]);
		const [nightly] = items(model.native.items);
		expect(nightly.picture).toBe(
			pictureKey({ kind: "avatar", glyph: "shape:codex", waits: true, dark: false, size: 36 }),
		);
		expect(model.targets[nightly.id]).toEqual({ kind: "schedules" });
		const listed = menuBarModel(facts({ rows: [row("lead")], schedules, unreadChannels: 1, count: 2 }));
		expect(texts(listed.native.items)).toEqual(["lead", "Nightly review", t("team.title"), ...APP_ROWS]);
	});

	it("says there is nothing yet, in a row that can't be chosen", () => {
		const model = menuBarModel(facts());
		expect(texts(model.native.items)).toEqual([t("app.menuBar.empty"), ...APP_ROWS]);
		const [empty] = items(model.native.items);
		expect(empty.enabled).toBe(false);
		expect(model.targets[empty.id]).toBeUndefined();
	});

	it("gives that row no picture on Windows, which would draw it as a grey square", () => {
		const pictures = (platform: "macos" | "windows" | "linux") => {
			const model = menuBarModel(facts({ look: { platform, dark: false, pixelRatio: 1 } }));
			expect(items(model.native.items)[0], platform).toMatchObject({ id: "empty", enabled: false });
			return items(model.native.items).map((each) =>
				each.picture === undefined ? "none" : model.pictures[each.picture]?.kind,
			);
		};
		// The rows that can be chosen keep theirs, so the words line up.
		expect(pictures("windows")).toEqual(["none", "blank", "blank", "blank", "blank"]);
		expect(pictures("macos")).toEqual(["blank", "blank", "blank", "blank", "blank"]);
		expect(pictures("linux")).toEqual(["blank", "blank", "blank", "blank", "blank"]);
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

	it("puts Quick message right above Open Dure in every menu, with its key only while held", () => {
		const blank = pictureKey({ kind: "blank", size: 36 });
		for (const model of [menuBarModel(facts()), menuBarModel(facts({ rows: [row("lead")], unreadChannels: 1 }))]) {
			const ids = items(model.native.items).map((each) => each.id);
			expect(ids.indexOf("open") - ids.indexOf("quick-message")).toBe(1);
			expect(items(model.native.items).find((each) => each.id === "quick-message")).toEqual({
				kind: "item",
				id: "quick-message",
				text: t("app.menuBar.quickMessage"),
				picture: blank,
				reveal: false,
			});
			expect(model.targets["quick-message"]).toEqual({ kind: "quickMessage" });
		}
		const held = menuBarModel(facts({ quickMessageShortcut: "Control+Alt+KeyK" }));
		expect(items(held.native.items).find((each) => each.id === "quick-message")).toMatchObject({
			text: t("app.menuBar.quickMessage"),
			accelerator: "Control+Alt+KeyK",
		});
		// No other row carries a key.
		expect(items(held.native.items).filter((each) => each.accelerator !== undefined)).toHaveLength(1);
	});

	it("leaves the window where it is only for Quick message: every other row opens something in it", () => {
		const model = menuBarModel(facts({ rows: [row("lead"), row("helper", { waits: true })], unreadChannels: 2 }));
		const kept = items(model.native.items).filter((each) => each.reveal !== undefined);
		expect(kept.map((each) => [each.id, each.reveal])).toEqual([["quick-message", false]]);
	});

	it("gives the row its key only where the menu draws it as that key", () => {
		const accelerator = (platform: "macos" | "windows" | "linux", shortcut: string) => {
			const look = { platform, dark: false, pixelRatio: 1 };
			const model = menuBarModel(facts({ quickMessageShortcut: shortcut, look }));
			return items(model.native.items).find((each) => each.id === "quick-message")?.accelerator;
		};
		expect(accelerator("macos", "Shift+Super+KeyK")).toBe("Shift+Super+KeyK");
		for (const platform of ["windows", "linux"] as const) {
			expect(accelerator(platform, "Control+Alt+KeyK"), platform).toBe("Control+Alt+KeyK");
			// The Windows tray refused a row with the Windows key, and every row
			// after it went missing.
			expect(accelerator(platform, "Super+KeyK"), platform).toBeUndefined();
		}
	});

	it("lines the rows without an avatar up with the names", () => {
		const model = menuBarModel(facts({ rows: [row("lead")] }));
		const blank = pictureKey({ kind: "blank", size: 36 });
		expect(
			items(model.native.items)
				.filter((each) => !each.id.startsWith("conversation:"))
				.map((each) => each.picture),
		).toEqual([blank, blank, blank, blank]);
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

	describe("on Linux, where the tray has no tooltip and a desktop may draw no picture in a menu", () => {
		const linux = (more: Partial<MenuBarFacts>) =>
			menuBarModel(facts({ look: { platform: "linux", dark: false, pixelRatio: 1 }, ...more }));

		it("says how many wait in a line of its own, has those rows under it and rules them off from the rest", () => {
			const model = linux({
				rows: [row("lead-agents", { waits: true }), row("release-notes"), row("docs", { waits: true })],
				waiting: 2,
				count: 2,
			});
			expect(texts(model.native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 2 }),
				"lead-agents",
				"docs",
				"—",
				"release-notes",
				...APP_ROWS,
			]);
			const [line] = items(model.native.items);
			expect(line).toMatchObject({ id: "waiting", enabled: false });
			expect(model.targets[line.id]).toBeUndefined();
			// Each row still opens its own conversation.
			expect(model.targets[items(model.native.items)[2].id]).toMatchObject({ key: "local\ndocs" });
		});

		it("keeps the way to the rest that wait, and Channels, with what waits", () => {
			const rows = Array.from({ length: 12 }, (_, index) => row(`agent-${index}`, { waits: index < 10 }));
			const model = linux({ rows, waiting: 10, count: 13, unreadChannels: 3 });
			expect(texts(model.native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 13 }),
				...rows.slice(0, 8).map((each) => each.name),
				t("app.menuBar.more", { count: 2 }),
				t("team.title"),
				...APP_ROWS,
			]);
		});

		it("lists eight of twelve that wait, says how many more, and rules them off from the app's rows", () => {
			const rows = Array.from({ length: 12 }, (_, index) => row(`agent-${index}`, { waits: true }));
			const model = linux({ rows, waiting: 12, count: 12 });
			expect(texts(model.native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 12 }),
				...rows.slice(0, 8).map((each) => each.name),
				t("app.menuBar.more", { count: 4 }),
				...APP_ROWS,
			]);
			expect(APP_ROWS[0]).toBe("—");
		});

		it("lists the rows as everywhere while nothing waits", () => {
			const model = linux({ rows: [row("lead-agents"), row("release-notes")] });
			expect(texts(model.native.items)).toEqual(["lead-agents", "release-notes", ...APP_ROWS]);
		});

		it("rules unread channels off from the rows when no conversation waits", () => {
			const model = linux({ rows: [row("release-notes")], unreadChannels: 2, count: 2 });
			expect(texts(model.native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 2 }),
				t("team.title"),
				"—",
				"release-notes",
				...APP_ROWS,
			]);
		});

		it("lists the schedules that wait with what waits, above the rule", () => {
			const schedules = [{ scheduleId: "nightly", name: "Nightly review", provider: "codex" }];
			const model = linux({
				rows: [row("release-notes"), row("lead-agents", { waits: true })],
				waiting: 1,
				schedules,
				count: 2,
			});
			expect(texts(model.native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 2 }),
				"lead-agents",
				"Nightly review",
				"—",
				"release-notes",
				...APP_ROWS,
			]);
		});

		it("puts no rule above the line that says there is no conversation yet", () => {
			expect(texts(linux({}).native.items)).toEqual([t("app.menuBar.empty"), ...APP_ROWS]);
			expect(texts(linux({ unreadChannels: 1, count: 1 }).native.items)).toEqual([
				t("app.menuBar.waitingLine", { count: 1 }),
				t("team.title"),
				t("app.menuBar.empty"),
				...APP_ROWS,
			]);
		});

		it("says the number on no other system, where the icon or its tooltip does", () => {
			for (const platform of ["macos", "windows"] as const) {
				const model = menuBarModel(
					facts({
						rows: [row("release-notes"), row("lead-agents", { waits: true })],
						waiting: 1,
						count: 1,
						look: { platform, dark: false, pixelRatio: 1 },
					}),
				);
				expect(texts(model.native.items), platform).toEqual(["release-notes", "lead-agents", ...APP_ROWS]);
			}
		});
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
