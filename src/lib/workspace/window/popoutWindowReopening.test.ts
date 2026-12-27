// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import { reopenPopoutWindows } from "./popoutWindowReopening";
import { savedWindowFrame } from "./windowSavedFrame";

const native = vi.hoisted(() => ({ list: vi.fn(), open: vi.fn() }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getAllWebviewWindows: native.list,
}));
vi.mock("./windows", () => ({ openPopoutWindow: native.open }));

/** The saved layout of a Space with these panes. */
function layout(...panelIds: string[]) {
	return {
		grid: {
			root: {
				type: "branch",
				data: panelIds.length
					? [
							{
								type: "leaf",
								data: { id: "g", views: panelIds, activeView: panelIds[0] },
								size: 800,
							},
						]
					: [],
				size: 600,
			},
			width: 800,
			height: 600,
			orientation: "HORIZONTAL",
		},
		panels: Object.fromEntries(
			panelIds.map((id) => [
				id,
				{ id, contentComponent: "terminal", params: { sessionId: id } },
			]),
		),
	};
}
/** The windows the app has now, by label. */
const windowsAre = (...labels: string[]) =>
	native.list.mockResolvedValue(labels.map((label) => ({ label })));
const spaceIds = () => useStore.getState().spaces.map((space) => space.id);
/** A window that comes back takes no keyboard: the person did not ask for it. */
const unfocused = { focus: false };

/** A Space with panes moved out of "home", and one a failed move left empty. */
const saved = () => ({
	spaces: [
		{ id: "home", name: "Home" },
		{ id: "held", name: "chat-a", kind: "popout" as const, originSpaceId: "home" },
		{ id: "empty", name: "Left", kind: "popout" as const, originSpaceId: "home" },
	],
	layouts: {
		home: layout("term:a"),
		held: layout("agent:chat"),
		empty: layout(),
	},
	activeSpaceId: "home",
});

beforeEach(() => {
	native.list.mockReset();
	native.open.mockReset().mockResolvedValue(true);
	localStorage.clear();
	windowsAre("main");
	useStore.setState(saved());
});
afterEach(() => {
	vi.restoreAllMocks();
	useStore.setState({ spaces: [], layouts: {} });
});

it("opens the window of a popout Space that holds panes, without the keyboard", async () => {
	// A session, diff or source control window shows no Space.
	windowsAre("main", "win-session-chat", "win-diff-chat", "win-source-control");
	await reopenPopoutWindows();
	expect(native.open.mock.calls).toEqual([["held", "chat-a", unfocused]]);
	// Its panes stay where they are: the window shows them.
	expect(useStore.getState().layouts.held).toEqual(layout("agent:chat"));
});

it("drops the saved size and place of a popout window whose Space is gone, and of no other window", async () => {
	const frame = { x: 300, y: 200, width: 900, height: 600 };
	localStorage.setItem(
		"dure-window-frames",
		JSON.stringify({
			"win-popout-held": frame,
			"win-popout-gone": frame,
			"win-popout-late": frame,
			"win-session-chat": frame,
		}),
	);
	// A Space whose identity makes no window label is passed over.
	useStore.setState((state) => ({
		spaces: [
			...state.spaces,
			{ id: "no label", name: "Odd", kind: "popout", originSpaceId: "home" },
		],
	}));

	const reopened = reopenPopoutWindows();
	// A popout Space made before the cleanup's turn comes keeps its window's.
	useStore.setState((state) => ({
		spaces: [
			...state.spaces,
			{ id: "late", name: "Late", kind: "popout", originSpaceId: "home" },
		],
	}));
	await reopened;

	await vi.waitFor(() =>
		expect(savedWindowFrame(localStorage, "win-popout-gone")).toBeNull(),
	);
	for (const label of ["win-popout-held", "win-popout-late", "win-session-chat"])
		expect(savedWindowFrame(localStorage, label)).toEqual(frame);
	expect(native.open.mock.calls).toEqual([["held", "chat-a", unfocused]]);

	// With no popout Space left, none of their windows keeps one.
	useStore.setState({ spaces: [{ id: "home", name: "Home" }] });
	await reopenPopoutWindows();
	await vi.waitFor(() =>
		expect(savedWindowFrame(localStorage, "win-popout-held")).toBeNull(),
	);
	expect(savedWindowFrame(localStorage, "win-session-chat")).toEqual(frame);
});

it.each([
	["its own window", "win-popout-held"],
	["another popout window", "win-popout-elsewhere"],
	["a full window", "win-1798222615771-1"],
])("changes nothing while %s is open", async (_window, label) => {
	// That window may show one of these Spaces, or be moving panes into one.
	windowsAre("main", label);
	await reopenPopoutWindows();
	expect(native.open).not.toHaveBeenCalled();
	expect(spaceIds()).toEqual(["home", "held", "empty"]);
});

it("removes a popout Space left without panes", async () => {
	await reopenPopoutWindows();
	expect(spaceIds()).toEqual(["home", "held"]);
	expect(useStore.getState().layouts).not.toHaveProperty("empty");
});

it("keeps a popout Space whose layout is missing or cannot be read", async () => {
	useStore.setState((state) => ({
		spaces: [
			...state.spaces,
			{ id: "unread", name: "Unread", kind: "popout", originSpaceId: "home" },
			{ id: "lost", name: "Lost", kind: "popout", originSpaceId: "home" },
		],
		layouts: { ...state.layouts, unread: { panels: "?" } },
	}));
	await reopenPopoutWindows();
	expect(spaceIds()).toEqual(["home", "held", "unread", "lost"]);
	expect(native.open.mock.calls).toEqual([["held", "chat-a", unfocused]]);
});

it("asks for no windows when there is no popout Space", async () => {
	useStore.setState({ spaces: [{ id: "home", name: "Home" }] });
	await reopenPopoutWindows();
	expect(native.list).not.toHaveBeenCalled();
});

it("changes nothing when the windows cannot be listed", async () => {
	const logged = vi.spyOn(console, "error").mockImplementation(() => {});
	native.list.mockRejectedValue(new Error("no answer"));
	await reopenPopoutWindows();
	expect(native.open).not.toHaveBeenCalled();
	expect(spaceIds()).toEqual(["home", "held", "empty"]);
	expect(logged).toHaveBeenCalledOnce();
});

it("goes on to the next Space when one window cannot be opened", async () => {
	const logged = vi.spyOn(console, "error").mockImplementation(() => {});
	useStore.setState((state) => ({
		spaces: [
			...state.spaces,
			{ id: "second", name: "chat-b", kind: "popout", originSpaceId: "home" },
		],
		layouts: { ...state.layouts, second: layout("agent:b") },
	}));
	native.open.mockRejectedValueOnce(new Error("no window"));
	await reopenPopoutWindows();
	expect(native.open.mock.calls).toEqual([
		["held", "chat-a", unfocused],
		["second", "chat-b", unfocused],
	]);
	expect(logged).toHaveBeenCalledOnce();
});

/** A newly loaded page: the start runs once for each load, so each test of it
 *  loads the module, and the store it reads, again. `loaded` is whether the
 *  saved state has loaded; `finish` loads it. */
async function newlyLoadedPage(loaded: boolean) {
	vi.resetModules();
	const [{ startPopoutWindowReopening }, { useStore: store }] =
		await Promise.all([import("./popoutWindowReopening"), import("@/store")]);
	store.setState(saved());
	const page = { start: startPopoutWindowReopening, loaded, finish: () => {} };
	vi.spyOn(store.persist, "hasHydrated").mockImplementation(() => page.loaded);
	vi.spyOn(store.persist, "onFinishHydration").mockImplementation(
		(listener) => {
			page.finish = () => {
				page.loaded = true;
				listener(store.getState());
			};
			return () => {};
		},
	);
	return page;
}
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

it("starts at once when the saved state has loaded, and once only", async () => {
	const page = await newlyLoadedPage(true);
	page.start();
	await vi.waitFor(() => expect(native.open).toHaveBeenCalledOnce());
	// Neither a later load, as when another window writes, nor the app's own
	// retry after an error starts it again.
	page.finish();
	page.start();
	await settled();
	expect(native.list).toHaveBeenCalledOnce();
	expect(native.open).toHaveBeenCalledOnce();
});

it("waits for the saved state to load", async () => {
	const page = await newlyLoadedPage(false);
	page.start();
	await settled();
	expect(native.list).not.toHaveBeenCalled();
	page.finish();
	await vi.waitFor(() => expect(native.open).toHaveBeenCalledOnce());
});
