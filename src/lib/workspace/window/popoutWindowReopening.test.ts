import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import {
	reopenPopoutWindows,
	startPopoutWindowReopening,
} from "./popoutWindowReopening";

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
	vi.restoreAllMocks();
	useStore.setState({ spaces: [], layouts: {} });
});

it("opens the window of a popout Space that holds panes and has none", async () => {
	await reopenPopoutWindows();
	expect(native.open.mock.calls).toEqual([["held", "chat-a"]]);
	// Its panes stay where they are: the window shows them.
	expect(useStore.getState().layouts.held).toEqual(layout("agent:chat"));
});

it("leaves alone a popout Space whose window is there", async () => {
	windowsAre("main", "win-popout-held", "win-popout-empty");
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

it("removes a popout Space left without panes while no other window shows Spaces", async () => {
	// A session, diff or source control window shows no Space.
	windowsAre("main", "win-session-chat", "win-diff-chat", "win-source-control");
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

it.each([
	["a full window", "win-1798222615771-1"],
	["a popout window", "win-popout-elsewhere"],
])("keeps an empty popout Space while %s is open", async (_window, label) => {
	// A move made in that window may be opening it right now.
	windowsAre("main", label);
	await reopenPopoutWindows();
	expect(spaceIds()).toEqual(["home", "held", "empty"]);
	// The Space with panes still gets its window.
	expect(native.open.mock.calls).toEqual([["held", "chat-a"]]);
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
			// No window can carry this name.
			{ id: "not a label", name: "odd", kind: "popout", originSpaceId: "home" },
			...state.spaces,
			{ id: "second", name: "chat-b", kind: "popout", originSpaceId: "home" },
		],
		layouts: {
			...state.layouts,
			"not a label": layout("agent:odd"),
			second: layout("agent:b"),
		},
	}));
	// The opener says so itself when it could not open a window.
	native.open.mockResolvedValueOnce(false);
	await reopenPopoutWindows();
	expect(native.open.mock.calls).toEqual([
		["held", "chat-a"],
		["second", "chat-b"],
	]);
	expect(logged).toHaveBeenCalledOnce();
});

it("starts once the saved state has loaded, and once only", async () => {
	let loaded = false;
	let finish = () => {};
	vi.spyOn(useStore.persist, "hasHydrated").mockImplementation(() => loaded);
	vi.spyOn(useStore.persist, "onFinishHydration").mockImplementation(
		(listener) => {
			finish = () => listener(useStore.getState());
			return () => {};
		},
	);
	startPopoutWindowReopening();
	await Promise.resolve();
	expect(native.list).not.toHaveBeenCalled();
	loaded = true;
	finish();
	await vi.waitFor(() => expect(native.open).toHaveBeenCalledOnce());
	// A later load, as when another window writes, opens nothing again.
	finish();
	await new Promise((resolve) => setTimeout(resolve, 0));
	expect(native.list).toHaveBeenCalledOnce();
	expect(native.open).toHaveBeenCalledOnce();
});
