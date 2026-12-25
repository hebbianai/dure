import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import { reopenPopoutWindows } from "./popoutWindowReopening";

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

beforeEach(() => {
	native.list.mockReset();
	native.open.mockReset().mockResolvedValue(true);
	windowsAre("main");
	useStore.setState({
		spaces: [
			{ id: "home", name: "Home" },
			{ id: "held", name: "chat-a", kind: "popout", originSpaceId: "home" },
			{ id: "empty", name: "Left", kind: "popout", originSpaceId: "home" },
		],
		layouts: {
			home: layout("term:a"),
			held: layout("agent:chat"),
			empty: layout(),
		},
		activeSpaceId: "home",
	});
});
afterEach(() => {
	vi.doUnmock("@/store");
	vi.restoreAllMocks();
	useStore.setState({ spaces: [], layouts: {} });
});

it("opens the window of a popout Space that holds panes", async () => {
	// A session, diff or source control window shows no Space.
	windowsAre("main", "win-session-chat", "win-diff-chat", "win-source-control");
	await reopenPopoutWindows();
	expect(native.open.mock.calls).toEqual([["held", "chat-a"]]);
	// Its panes stay where they are: the window shows them.
	expect(useStore.getState().layouts.held).toEqual(layout("agent:chat"));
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

it("leaves alone a popout Space that this window shows", async () => {
	useStore.setState({ activeSpaceId: "held" });
	await reopenPopoutWindows();
	expect(native.open).not.toHaveBeenCalled();
});

it("keeps an empty popout Space that this window shows", async () => {
	useStore.setState({ activeSpaceId: "empty" });
	await reopenPopoutWindows();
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
	expect(native.open.mock.calls).toEqual([["held", "chat-a"]]);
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
		["held", "chat-a"],
		["second", "chat-b"],
	]);
	expect(logged).toHaveBeenCalledOnce();
});

/** The start as a newly loaded page has it: it runs once for each load. */
async function startOfALoad() {
	const store = await vi.importActual<typeof import("@/store")>("@/store");
	vi.resetModules();
	vi.doMock("@/store", () => store);
	const { startPopoutWindowReopening } = await import("./popoutWindowReopening");
	return startPopoutWindowReopening;
}
/** The saved state's loading, in the test's hands. */
function savedState(loaded: boolean) {
	const saved = { loaded, finish: () => {} };
	vi.spyOn(useStore.persist, "hasHydrated").mockImplementation(
		() => saved.loaded,
	);
	vi.spyOn(useStore.persist, "onFinishHydration").mockImplementation(
		(listener) => {
			saved.finish = () => {
				saved.loaded = true;
				listener(useStore.getState());
			};
			return () => {};
		},
	);
	return saved;
}
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

it("starts at once when the saved state has loaded, and once only", async () => {
	const start = await startOfALoad();
	const saved = savedState(true);
	start();
	await vi.waitFor(() => expect(native.open).toHaveBeenCalledOnce());
	// Neither a later load, as when another window writes, nor the app's own
	// retry after an error starts it again.
	saved.finish();
	start();
	await settled();
	expect(native.list).toHaveBeenCalledOnce();
	expect(native.open).toHaveBeenCalledOnce();
});

it("waits for the saved state to load", async () => {
	const start = await startOfALoad();
	const saved = savedState(false);
	start();
	await settled();
	expect(native.list).not.toHaveBeenCalled();
	saved.finish();
	await vi.waitFor(() => expect(native.open).toHaveBeenCalledOnce());
});
