import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { MenuBarNativeModel, MenuBarPixels } from "@/lib/ipc/menuBar";

const mocks = vi.hoisted(() => ({
	openWorkConversation: vi.fn(async (_place: { organization: string; conversation: string }) => undefined),
	bringWindowForward: vi.fn(async () => undefined),
	runAppCommand: vi.fn((_request: { command: string }) => undefined),
	quickMessageShow: vi.fn(async () => undefined),
}));

vi.mock("@/lib/work/openWorkConversation", () => ({ openWorkConversation: mocks.openWorkConversation }));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward: mocks.bringWindowForward }));
vi.mock("@/lib/commands/appCommandRunner", () => ({ runAppCommand: mocks.runAppCommand }));
vi.mock("@/lib/ipc/quickMessage", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/quickMessage")>()),
	quickMessageShow: mocks.quickMessageShow,
}));

import { installMenuBarItem } from "@/lib/menuBar/menuBarItem";
import { type MenuBarConversation, type MenuBarCopy, menuBarCopy } from "@/lib/menuBar/menuBarModel";
import { type MenuBarPicture, pictureKey } from "@/lib/menuBar/menuBarPictures";
import { useQuickMessageShortcutState } from "@/lib/quickMessage/quickMessageShortcut";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { turnWorkPreview, workPreviewOn } from "@/lib/work/workPreview";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";

interface List {
	rows: MenuBarConversation[];
	waiting: number;
	count: number;
	unreadChannels: number;
}

const row = (name: string, more: Partial<MenuBarConversation> = {}): MenuBarConversation => ({
	key: `local\n${name}`,
	name,
	computer: "This computer",
	provider: "claude",
	waits: false,
	...more,
});

/** Lets the sends that are under way finish. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function install({
	available = true,
	answer = async (): Promise<"shown" | "unavailable"> => "shown",
	side = 1,
	heldFromApp = false,
}: {
	available?: boolean;
	answer?: () => Promise<"shown" | "unavailable">;
	side?: number;
	/** Reads the held shortcut from the saved key and what the native side
	 * says it holds, not from `facts`. */
	heldFromApp?: boolean;
} = {}) {
	const sent: MenuBarNativeModel[] = [];
	const facts = {
		list: { rows: [], waiting: 0, count: 0, unreadChannels: 0 } as List,
		held: null as string | null,
		look: { dark: false, pixelRatio: 2 },
		copy: menuBarCopy() as MenuBarCopy,
	};
	const heard: Record<"list" | "held" | "look" | "language", (() => void) | undefined> = {
		list: undefined,
		held: undefined,
		look: undefined,
		language: undefined,
	};
	const hear = (what: keyof typeof heard) => (changed: () => void) => {
		heard[what] = changed;
		return () => {
			heard[what] = undefined;
		};
	};
	let chosen: ((id: string) => void) | undefined;
	const unlisten = vi.fn(() => {
		chosen = undefined;
	});
	const show = vi.fn(async (model: MenuBarNativeModel) => {
		sent.push(model);
		return answer();
	});
	const draw = vi.fn(
		async (picture: MenuBarPicture): Promise<MenuBarPixels> => ({ width: side, height: side, rgba: pictureKey(picture) }),
	);
	const follow = vi.fn(hear("list"));
	const stop = installMenuBarItem({
		platform: "macos",
		available: () => available,
		show,
		onChosen: async (listener) => {
			chosen = listener;
			return unlisten;
		},
		draw,
		read: () => facts.list,
		follow,
		...(heldFromApp ? {} : { held: () => facts.held, followHeld: hear("held") }),
		look: { read: () => facts.look, follow: hear("look") },
		followLanguage: hear("language"),
		copy: () => facts.copy,
		defer: (run) => run(),
	});
	/** Changes what the menu lists and says so. */
	const change = (list: Partial<List>) => {
		facts.list = { ...facts.list, ...list };
		heard.list?.();
	};
	/** The id of the row with this text in the last model sent. */
	const idOf = (text: string) => {
		const found = sent[sent.length - 1]?.items.find((each) => each.kind === "item" && each.text === text);
		if (found?.kind !== "item") throw new Error(`no row ${text}`);
		return found.id;
	};
	const choose = async (id: string) => {
		chosen?.(id);
		await settle();
	};
	/** Holds this quick message shortcut, or none, and says so. */
	const hold = (accelerator: string | null) => {
		facts.held = accelerator;
		heard.held?.();
	};
	return { sent, facts, heard, show, draw, follow, unlisten, stop, change, hold, idOf, choose };
}

const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

beforeEach(() => {
	vi.clearAllMocks();
	useWindowSidebarStore.setState({ tab: "spaces" });
	useWorkConversationStore.setState({ selected: null, opening: null });
});

afterEach(() => {
	if (!workPreviewOn()) turnWorkPreview();
});

describe("installMenuBarItem", () => {
	it("shows the menu with every picture it names", async () => {
		const item = install();
		await settle();
		expect(item.sent).toHaveLength(1);
		const [model] = item.sent;
		const named = [model.icon, ...model.items.flatMap((each) => (each.kind === "item" && each.picture ? [each.picture] : []))];
		expect(Object.keys(model.pictures).sort()).toEqual([...new Set(named)].sort());
		expect(model.pictures[model.icon]).toEqual({ width: 1, height: 1, rgba: model.icon });
		expect(model).toMatchObject({ iconTemplate: true, title: null, tooltip: "Dure" });
		item.stop();
	});

	it("sends again only when the menu changed, each picture drawn once", async () => {
		const item = install();
		item.change({ rows: [row("lead")] });
		await settle();
		item.change({ count: 2, unreadChannels: 2 });
		await settle();
		// The same menu again, and a scale macOS pictures don't follow.
		item.change({});
		item.facts.look = { dark: false, pixelRatio: 1 };
		item.heard.look?.();
		await settle();
		expect(item.sent.map((model) => model.title)).toEqual([null, "2"]);
		const keys = item.draw.mock.calls.map(([picture]) => pictureKey(picture));
		expect(new Set(keys).size).toBe(keys.length);
		item.stop();
	});

	it("sends again when the quick message shortcut is held or let go", async () => {
		const item = install();
		await settle();
		const quickMessage = (model: MenuBarNativeModel) =>
			model.items.find((each) => each.kind === "item" && each.id === "quick-message");
		item.hold("Control+Alt+KeyK");
		await settle();
		item.hold(null);
		await settle();
		expect(item.sent.map((model) => quickMessage(model))).toEqual([
			expect.not.objectContaining({ accelerator: expect.anything() }),
			expect.objectContaining({ accelerator: "Control+Alt+KeyK" }),
			expect.not.objectContaining({ accelerator: expect.anything() }),
		]);
		item.stop();
	});

	it("shows the saved key while the native side says it holds that key, and sends again as that changes", async () => {
		const K = "Control+Alt+KeyK";
		const native = (accelerator: string | null, answer: "off" | "registered" | "taken") =>
			useQuickMessageShortcutState.setState({ native: { accelerator, answer }, followed: true });
		useStore.setState({ quickMessageShortcut: null });
		native(null, "off");
		const item = install({ heldFromApp: true });
		await settle();
		// Saved, and not held yet: the row claims nothing.
		useStore.getState().setQuickMessageShortcut(K);
		await settle();
		native(K, "registered");
		await settle();
		native(K, "taken");
		await settle();
		// Another key saved while K is held: K is no key of this menu's.
		native(K, "registered");
		await settle();
		useStore.getState().setQuickMessageShortcut("Control+Alt+KeyJ");
		await settle();
		item.stop();
		useStore.setState({ quickMessageShortcut: null });
		native(null, "off");
		const accelerators = item.sent.map((model) => {
			const found = model.items.find((each) => each.kind === "item" && each.id === "quick-message");
			return found?.kind === "item" ? found.accelerator : "missing";
		});
		expect(accelerators).toEqual([undefined, K, undefined, K, undefined]);
	});

	it("draws the avatars again for the other menu look", async () => {
		const item = install();
		item.change({ rows: [row("lead", { waits: true })], waiting: 1, count: 1 });
		await settle();
		item.facts.look = { dark: true, pixelRatio: 2 };
		item.heard.look?.();
		await settle();
		expect(item.sent).toHaveLength(2);
		const avatar = (model: MenuBarNativeModel) => model.items.find((each) => each.kind === "item")?.picture;
		expect(avatar(item.sent[1])).toBe(
			pictureKey({ kind: "avatar", glyph: "shape:claude", waits: true, dark: true, size: 36 }),
		);
		expect(avatar(item.sent[0])).not.toBe(avatar(item.sent[1]));
		item.stop();
	});

	it("follows the app's language", async () => {
		const item = install();
		await settle();
		// Words no catalog has, whatever language the test runs in.
		item.facts.copy = { ...menuBarCopy(), open: "Open the app" };
		item.heard.language?.();
		await settle();
		expect(item.sent).toHaveLength(2);
		expect(item.idOf("Open the app")).toBe("open");
		item.stop();
	});

	it("stops sending for good once the native side has no place for it", async () => {
		const item = install({ answer: async () => "unavailable" });
		await settle();
		expect(item.sent).toHaveLength(1);
		expect(item.heard).toEqual({ list: undefined, held: undefined, look: undefined, language: undefined });
		expect(item.unlisten).toHaveBeenCalledOnce();
		item.change({ count: 4 });
		await settle();
		expect(item.sent).toHaveLength(1);
		item.stop();
	});

	it("goes on after the native side refuses a menu", async () => {
		let refuse = true;
		const item = install({
			answer: async () => {
				if (refuse) {
					refuse = false;
					throw "malformed model";
				}
				return "shown";
			},
		});
		await settle();
		expect(warn).toHaveBeenCalledOnce();
		item.change({ count: 1 });
		await settle();
		expect(item.sent.map((model) => model.title)).toEqual([null, "1"]);
		item.stop();
	});

	it("sends no picture without pixels, which the native side refuses", async () => {
		const item = install({ side: 0 });
		await settle();
		expect(item.show).not.toHaveBeenCalled();
		expect(warn).toHaveBeenCalledOnce();
		item.stop();
	});

	it("shows nothing where no native side is there", async () => {
		const item = install({ available: false });
		await settle();
		expect(item.show).not.toHaveBeenCalled();
		expect(item.follow).not.toHaveBeenCalled();
		item.stop();
	});

	it("stops following on cleanup", async () => {
		const item = install();
		await settle();
		item.stop();
		item.change({ count: 3 });
		await settle();
		expect(item.sent).toHaveLength(1);
		expect(item.unlisten).toHaveBeenCalledOnce();
		expect(item.heard).toEqual({ list: undefined, held: undefined, look: undefined, language: undefined });
	});
});

describe("what the person chooses", () => {
	it("opens a conversation in Work where its backend keeps it", async () => {
		const place = { organization: "org-1", conversation: "dm-lead" };
		const item = install();
		item.change({ rows: [row("lead", { place, agentId: "lead" })] });
		await settle();
		await item.choose(item.idOf("lead"));
		// It brings the window forward and falls back to Channels itself.
		expect(mocks.openWorkConversation.mock.calls).toEqual([[place]]);
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
		item.stop();
	});

	it("selects the Work row of an agent with no conversation yet and shows Work", async () => {
		const item = install();
		item.change({ rows: [row("worker", { agentId: "worker" })] });
		await settle();
		await item.choose(item.idOf("worker"));
		expect(mocks.bringWindowForward).toHaveBeenCalledOnce();
		expect(useWorkConversationStore.getState().selected).toBe("local\nworker");
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(mocks.openWorkConversation).not.toHaveBeenCalled();
		item.stop();
	});

	it("selects the agent in the old Work screen while the new one is off", async () => {
		turnWorkPreview();
		const item = install();
		item.change({ rows: [row("worker", { agentId: "worker" })] });
		await settle();
		await item.choose(item.idOf("worker"));
		expect(useWorkViewStore.getState().selected).toBe("worker");
		expect(useWorkConversationStore.getState().selected).toBeNull();
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		item.stop();
	});

	it("shows Work for the rest that wait and Channels for its unread", async () => {
		const rows = Array.from({ length: 9 }, (_, index) => row(`agent-${index}`, { waits: true }));
		const item = install();
		item.change({ rows, waiting: 9, count: 11, unreadChannels: 2 });
		await settle();
		await item.choose("more");
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		await item.choose("channels");
		expect(useWindowSidebarStore.getState().tab).toBe("channels");
		expect(mocks.bringWindowForward).toHaveBeenCalledTimes(2);
		item.stop();
	});

	it("opens Settings through the app's own command", async () => {
		const item = install();
		await settle();
		await item.choose("settings");
		expect(mocks.runAppCommand.mock.calls).toEqual([[{ command: "open-settings" }]]);
		item.stop();
	});

	it("shows the quick message box where the window is", async () => {
		const item = install();
		await settle();
		await item.choose(item.idOf(t("app.menuBar.quickMessage")));
		expect(mocks.quickMessageShow).toHaveBeenCalledOnce();
		expect(mocks.bringWindowForward).not.toHaveBeenCalled();
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
		item.stop();
	});

	it("needs nothing for Open Dure, and nothing for a row it never sent", async () => {
		const item = install();
		await settle();
		await item.choose("open");
		await item.choose("quit");
		await item.choose("conversation:gone");
		expect(mocks.bringWindowForward).not.toHaveBeenCalled();
		expect(mocks.openWorkConversation).not.toHaveBeenCalled();
		expect(mocks.runAppCommand).not.toHaveBeenCalled();
		expect(mocks.quickMessageShow).not.toHaveBeenCalled();
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
		item.stop();
	});
});
