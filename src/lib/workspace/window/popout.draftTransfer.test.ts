// @vitest-environment jsdom
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createStore, type StoreApi } from "zustand/vanilla";
import {
	agentChatDraftKey,
	createAgentChatDraftStoreSlice,
} from "@/lib/agents/chat/agentChatDraftStoreSlice";
import {
	type AgentChatDraftTransfer,
	pendingAgentChatDraftMoves,
} from "@/lib/agents/chat/agentChatDraftMove";
import {
	endAgentChatDraftMoveWithoutDestination,
	recoverAgentChatDraftMove,
} from "@/lib/agents/chat/agentChatDraftMoveRecovery";
import { recoverCurrentDurableStoreProjection } from "@/lib/persistence/currentDurableProjectionRecovery";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { movePanelsToDesktop } from "@/lib/workspace/dock";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import {
	getDockview,
	movingPanels,
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { durableAppStorage, type useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { dismissShownToasts, shownToasts } from "@/test/shownToasts";
import { subscribeAgentSessionWindowCommands } from "./agentSessionWindowCommand";
import { executeAgentSessionWindowCommand } from "./agentSessionWindowCommandRuntime";
import { mountedWindowGeneration } from "./mountedWindowIdentity";
import {
	popOutPanels,
	popoutWindowStays,
	returnPopoutPanels,
} from "./popout";
import { reopenPopoutWindows } from "./popoutWindowReopening";

type State = ReturnType<typeof useStore.getState>;
const context = vi.hoisted(() => ({
	label: "main",
	destinationLabel: "",
	destinationId: "",
	source: null as unknown as typeof useStore,
	destination: null as unknown as StoreApi<State>,
	destinationApi: null as unknown as DockviewApi,
	listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
	commands: [] as Array<{ step: string; transfer: { id: string } }>,
	/** The windows that wait for an answer, the newest last. */
	callers: [] as string[],
	/** What a test adds to the time: the new window takes `mountTakes` to show
	 * its Space. */
	clock: 0,
	mountTakes: 0,
	/** The person closes the destination window after it showed its Space. */
	closedBeforeDraft: false,
	/** Or its page loads again: the same window with another Dockview. */
	reloadedBeforeDraft: false,
	/** The windows that have closed (`closeWindow`), and who hears of it. */
	closedWindows: new Set<string>(),
	windowWatchers: new Set<() => void>(),
	/** The window a draft is sent to closes as this step reaches it, once it
	 * has taken `closesAfter` commands of that step. */
	closesAt: "",
	closesAfter: 0,
	/** How long each cross-window wait of a move was given. */
	patience: [] as Array<{ wait: string; windowLabel?: string; ms?: number }>,
	closed: vi.fn(),
	drop: "",
	afterStage: null as null | (() => void),
	afterRecovery: null as null | (() => void),
	/** Reads of the store that still miss what the source saved. */
	staleReads: 0,
	open: vi.fn(),
	closeWindow: vi.fn(),
}));
vi.mock("@/store", async (original) => {
	const actual = await original<typeof import("@/store")>();
	context.source = actual.useStore;
	const current = () =>
		context.label === "main" ? actual.useStore : context.destination;
	return {
		...actual,
		useStore: Object.assign(
			(...args: Parameters<typeof useStore>) => actual.useStore(...args),
			{
				getState: () => current().getState(),
				setState: (...args: Parameters<typeof useStore.setState>) =>
					current().setState(...args),
				subscribe: (...args: Parameters<typeof useStore.subscribe>) =>
					current().subscribe(...args),
			},
		),
	};
});
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: context.label }),
	getAllWebviewWindows: async () => [{ label: context.label }],
}));
// The app's windows as a command's sender sees them: the first window and the
// one a move opened, until a test closes one.
vi.mock("./openWindows", () => ({
	tauriOpenWindows: () => ({
		labels: async () =>
			["main", context.destinationLabel].filter(
				(label) => label && !context.closedWindows.has(label),
			),
		listenChanged: async (onChange: () => void) => {
			context.windowWatchers.add(onChange);
			return () => context.windowWatchers.delete(onChange);
		},
	}),
}));
vi.mock("./windows", () => ({
	openPopoutWindow: context.open,
	closePopoutWindow: context.closeWindow,
	initialDesktopId: () => null,
	initialPopoutDesktopId: () => "source",
}));
vi.mock("@tauri-apps/api/window", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/window")>()),
	getCurrentWindow: () => ({ close: context.closed }),
}));
vi.mock("./mountedWorkspaceWindow", async (original) => ({
	...(await original<typeof import("./mountedWorkspaceWindow")>()),
	resolveReadyWorkspaceWindow: async (desktopId: string, waitMs?: number) => {
		context.patience.push({ wait: "ready", ms: waitMs });
		return mountOf(desktopId);
	},
	resolveMountedWorkspaceWindow: async (
		desktopId: string,
		windowLabel?: string,
		_transport?: unknown,
		waitMs?: number,
	) => {
		// With a limit, it is the destination asked again before its draft is sent.
		if (waitMs !== undefined) {
			context.patience.push({ wait: "again", windowLabel, ms: waitMs });
			if (context.closedBeforeDraft)
				throw new PaneCommandError(
					"pane_not_found",
					"The destination workspace has no unique mounted window.",
				);
			if (context.reloadedBeforeDraft)
				return { ...mountOf(desktopId), dockviewId: "after-reload" };
		}
		return mountOf(desktopId);
	},
	waitForMountedWorkspaceWindow: async (
		desktopId: string,
		windowLabel: string,
		waitMs?: number,
	) => {
		context.patience.push({ wait: "mount", windowLabel, ms: waitMs });
		context.clock += context.mountTakes;
		return mountOf(desktopId);
	},
}));
vi.mock("./mountedPaneWindow", async (original) => {
	const actual = await original<typeof import("./mountedPaneWindow")>();
	return {
		...actual,
		resolveMountedPaneWindow: (
			...args: Parameters<typeof actual.resolveMountedPaneWindow>
		) => {
			context.patience.push({ wait: "owner", ms: args[3] });
			return actual.resolveMountedPaneWindow(...args);
		},
	};
});
/** A window closes: it is no longer listed, and the windows hear of it. */
function closeWindow(label: string) {
	context.closedWindows.add(label);
	for (const heard of [...context.windowWatchers]) heard();
}
/** The window that shows a Space: the opened window shows its own, "main"
 * every other one. */
function mountOf(desktopId: string) {
	const opened = desktopId === context.destinationId;
	return {
		schemaVersion: 1 as const,
		desktopId,
		dockviewId: opened
			? context.destinationApi.id
			: (getDockview(desktopId)?.id ?? ""),
		windowLabel: opened ? context.destinationLabel : "main",
		windowGeneration: mountedWindowGeneration,
	};
}
vi.mock("@/lib/platform/tauriBridge", async (original) => ({
	...(await original<typeof import("@/lib/platform/tauriBridge")>()),
	listenWhenReady: async (
		event: string,
		callback: (event: { payload: unknown }) => void,
	) => {
		const key = `${context.label}:${event}`;
		const listeners = context.listeners.get(key) ?? new Set();
		context.listeners.set(key, listeners);
		listeners.add(callback);
		return () => listeners.delete(callback);
	},
}));
vi.mock("@tauri-apps/api/event", () => ({
	emit: async () => {},
	listen: async () => () => {},
	emitTo: async (
		target: { label: string },
		event: string,
		payload: Record<string, unknown>,
	) => {
		if (event.endsWith("/source-command")) {
			context.commands.push(
				payload as unknown as (typeof context.commands)[number],
			);
			if (
				context.closesAt === payload.step &&
				context.commands.filter((command) => command.step === payload.step)
					.length > context.closesAfter
			)
				closeWindow(target.label);
			// A window that has closed hears nothing.
			if (context.closedWindows.has(target.label)) return;
			context.callers.push(context.label);
			context.label = target.label;
		}
		if (event.endsWith("/source-command-result")) {
			// The answer goes back to the window that asked.
			context.label = context.callers.pop() ?? "main";
			if (context.commands[context.commands.length - 1]?.step === "stage")
				context.afterStage?.();
			if (context.closedWindows.has(target.label)) return;
			if (
				context.drop === "all" ||
				context.commands[context.commands.length - 1]?.step === context.drop
			)
				return;
		}
		for (const receive of context.listeners.get(`${target.label}:${event}`) ??
			[])
			receive({ payload });
	},
}));
vi.mock("@/lib/persistence/currentDurableProjectionRecovery", () => ({
	recoverCurrentDurableStoreProjection: async () => {
		if (context.staleReads > 0) {
			// This window read the store before the source's save showed there,
			// so its Space is still without the pane.
			context.staleReads -= 1;
			context.destinationApi.clear();
			return true;
		}
		// A window reads what the other one saved and shows its own Space from it.
		const main = context.label === "main";
		const saved = (main ? context.destination : context.source).getState();
		(main ? context.source : context.destination).setState({
			layouts: saved.layouts,
			spaces: saved.spaces,
		});
		const shown = main ? "source" : context.destinationId;
		(main ? getDockview(shown) : context.destinationApi)?.fromJSON(
			saved.layouts[shown] as Parameters<DockviewApi["fromJSON"]>[0],
			{ reuseExistingPanels: true },
		);
		context.afterRecovery?.();
		return true;
	},
}));
const identity = {
	agentId: "transfer-chat",
	backendProfileId: "local",
	interactionSessionId: "transfer-conversation",
};
const panelId = `agent:${identity.agentId}`;
const key = agentChatDraftKey(identity);
const image = { fileName: "초안.png", dataB64: "aW1hZ2UtYnl0ZXM=" };
const cleanups: Array<() => void> = [];
function dock(id: string) {
	const element = document.createElement("div");
	document.body.append(element);
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
			dispose() {},
		}),
	});
	api.layout(800, 600);
	registerDockview(id, api);
	cleanups.push(() => {
		unregisterDockview(id, api);
		api.dispose();
		element.remove();
	});
	return api;
}
beforeEach(() => {
	context.label = "main";
	context.commands = [];
	context.callers = [];
	context.patience = [];
	context.clock = 0;
	context.mountTakes = 0;
	context.closedBeforeDraft = false;
	context.reloadedBeforeDraft = false;
	context.closedWindows.clear();
	context.windowWatchers.clear();
	context.closesAt = "";
	context.closesAfter = 0;
	context.listeners.clear();
	context.drop = "";
	context.afterStage = null;
	context.afterRecovery = null;
	context.staleReads = 0;
	movingPanels.clear();
	context.closed.mockReset().mockResolvedValue(undefined);
	context.closeWindow.mockReset().mockResolvedValue(undefined);
	context.source.setState({
		spaces: [{ id: "source", name: "Source" }],
		activeSpaceId: "source",
		layouts: {},
		projects: [],
		agents: [
			managedAgentFixture({
				id: identity.agentId,
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: identity.backendProfileId,
					interactionSessionId: identity.interactionSessionId,
				},
			}),
		],
		chatDrafts: {},
		chatDraftMoves: {},
		chatDraftMoveReceipts: {},
		chatDraftEpochs: {},
	});
	context.source.getState().updateChatDraft(identity, () => ({
		text: "한글 초안\n ",
		attachments: [image],
	}));
	context.open.mockReset().mockImplementation(async (id: string) => {
		context.destinationId = id;
		context.destinationLabel = `win-popout-${id}`;
		context.destinationApi = dock(id);
		context.destination = createStore<State>((set) => ({
			...context.source.getState(),
			...createAgentChatDraftStoreSlice(set),
			activeSpaceId: id,
		}));
		context.label = context.destinationLabel;
		cleanups.push(
			subscribeAgentSessionWindowCommands(executeAgentSessionWindowCommand),
		);
		await Promise.resolve();
		context.label = "main";
		return true;
	});
});
const failuresSaid = () =>
	shownToasts().filter((toast) => toast.severity === "error");
afterEach(() => {
	context.label = "main";
	for (const stop of cleanups.splice(0).reverse()) stop();
	movingPanels.clear();
	vi.useRealTimers();
	dismissShownToasts();
});
function source(
	id = panelId,
	params: Record<string, unknown> = { agentRef: { agentId: identity.agentId } },
	component = "agent",
) {
	const api = dock("source");
	api.addPanel({ id, component, title: "Chat", params });
	context.source.getState().saveLayout("source", api.toJSON());
	return api;
}

it("popout transfers exact text/images through the actual command parser/runtime into an independent destination store", async () => {
	const api = source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	const id = await popOutPanels("source", [panelId]);
	expect(id).toBe(context.destinationId);
	expect(context.destination.getState().chatDrafts[identity.agentId]).toEqual(
		before,
	);
	expect(
		context.source.getState().chatDrafts[identity.agentId],
	).toBeUndefined();
	expect(api.getPanel(panelId)).toBeUndefined();
	expect(context.destinationApi.getPanel(panelId)).toBeDefined();
	expect(context.commands.map((command) => command.step)).toEqual([
		"stage",
		"commit",
	]);
	expect(
		new Set(context.commands.map((command) => command.transfer.id)).size,
	).toBe(1);
	context.destination
		.getState()
		.updateChatDraft(identity, (draft) => ({ ...draft, text: "새 창의 편집" }));
	expect(
		context.destination.getState().chatDrafts[identity.agentId][key].text,
	).toBe("새 창의 편집");
	// The window this move opened gets half a minute in all: to load, and
	// then for every window to say which panes it shows.
	const rest = expect.any(Number);
	expect(context.patience).toEqual([
		{ wait: "mount", windowLabel: context.destinationLabel, ms: 30_000 },
		{ wait: "owner", ms: rest },
		// Asked again last, before the draft is sent to it.
		{ wait: "again", windowLabel: context.destinationLabel, ms: rest },
	]);
	for (const { ms } of context.patience.slice(1)) {
		expect(ms).toBeGreaterThan(20_000);
		expect(ms).toBeLessThanOrEqual(30_000);
	}
});

it("the time a new window took to show its Space comes off what the windows get to answer", async () => {
	source();
	const real = Date.now.bind(Date);
	const now = vi
		.spyOn(Date, "now")
		.mockImplementation(() => real() + context.clock);
	try {
		context.mountTakes = 29_900;
		expect(await popOutPanels("source", [panelId])).toBe(context.destinationId);
	} finally {
		now.mockRestore();
	}
	// Half a second, as for any open window: not thirty more.
	expect(context.patience).toEqual([
		{ wait: "mount", windowLabel: context.destinationLabel, ms: 30_000 },
		{ wait: "owner", ms: 500 },
		{ wait: "again", windowLabel: context.destinationLabel, ms: 500 },
	]);
});

it("a new window closed before the draft is sent ends the move with nothing left behind", async () => {
	const api = source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		context.closedBeforeDraft = true;
		expect(await popOutPanels("source", [panelId])).toBeNull();
		expect(String(log.mock.calls[0]?.[0])).toContain("[pane popout:source]");
	} finally {
		log.mockRestore();
	}
	// Nothing was sent to the window that is gone, and nothing waits for it.
	expect(context.commands).toEqual([]);
	expect(context.source.getState().chatDraftMoves).toEqual({});
	expect(context.source.getState().chatDrafts[identity.agentId]).toEqual(
		before,
	);
	expect(api.getPanel(panelId)).toBeDefined();
	expect(
		context.source
			.getState()
			.spaces.some((space) => space.id === context.destinationId),
	).toBe(false);
	expect(context.closeWindow.mock.calls).toEqual([[context.destinationId]]);
	expect(failuresSaid().map((toast) => toast.paneId)).toEqual([panelId]);
});

it("a new window that closes before it takes the draft ends the move at once, with nothing left to settle", async () => {
	const api = source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	context.closesAt = "stage";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let moved: string | null | undefined;
	const pending = popOutPanels("source", [panelId]).then((result) => {
		moved = result;
	});
	try {
		// Not after the two minutes that a window is given to answer, twice.
		await vi.waitFor(() => expect(moved).toBeNull());
		expect(String(log.mock.calls[0]?.[1])).toContain("sent to is closed");
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"abort",
		]);
		// The draft stays with its pane, and can be edited again.
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
		expect(api.getPanel(panelId)).toBeDefined();
		context.source.getState().updateChatDraft(identity, (draft) => draft);
		// The Space opened for the move goes, and the pane says that it stayed.
		expect(
			context.source
				.getState()
				.spaces.some((space) => space.id === context.destinationId),
		).toBe(false);
		expect(failuresSaid().map((toast) => toast.paneId)).toEqual([panelId]);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		log.mockRestore();
	}
});

it("a new window that closes with the pane, before it confirmed the draft, leaves no move to settle", async () => {
	const api = source();
	context.closesAt = "commit";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let moved: string | null | undefined;
	const pending = popOutPanels("source", [panelId]).then((result) => {
		moved = result;
	});
	try {
		await vi.waitFor(() => expect(moved).toBeNull());
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
		// The pane left for that window, and its draft went with it.
		expect(api.getPanel(panelId)).toBeUndefined();
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("departed");
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(
			context.source
				.getState()
				.spaces.some((space) => space.id === context.destinationId),
		).toBe(true);
		expect(context.closeWindow).not.toHaveBeenCalled();
		expect(failuresSaid()).toEqual([]);
		const left = context.commands[0]
			.transfer as unknown as AgentChatDraftTransfer;
		// Ended once: asked again, it changes nothing.
		expect(await endAgentChatDraftMoveWithoutDestination(left)).toBeUndefined();
		// Checking the ended move fails, because the window is closed, and
		// changes nothing.
		await expect(
			recoverAgentChatDraftMove({ transfer: left, intent: "finish" }),
		).rejects.toThrow("sent to is closed");
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("departed");
		// So the pane is not refused when it comes back to this window.
		context.source.getState().applyChatDraftMove({
			action: "stage",
			packet: { transfer: { ...left, id: crypto.randomUUID() }, drafts: {} },
		});
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("destination");
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		log.mockRestore();
	}
});

it.each(["finish", "cancel"] as const)(
	"a move left pending ends at once when asked to %s after its new window closed",
	async (intent) => {
		const api = source();
		const before = context.source.getState().chatDrafts[identity.agentId];
		context.drop = "all";
		vi.useFakeTimers();
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		// Who follows this window's store, to see the kept Space's watcher go.
		const following = new Set<unknown>();
		const subscribe = context.source.subscribe.bind(context.source);
		const followed = vi
			.spyOn(context.source, "subscribe")
			.mockImplementation((...args: Parameters<typeof subscribe>) => {
				following.add(args[0]);
				const stop = subscribe(...args);
				return () => {
					following.delete(args[0]);
					stop();
				};
			});
		const pending = popOutPanels("source", [panelId]);
		try {
			await vi.waitFor(() =>
				expect(context.commands.map((command) => command.step)).toContain(
					"stage",
				),
			);
			await vi.advanceTimersByTimeAsync(240_002);
			expect(await pending).toBeNull();
			// Whatever else changes meanwhile, the Space goes on waiting.
			context.source.setState({});
			const whilePending = following.size;
			const { transfer } =
				context.source.getState().chatDraftMoves[identity.agentId];
			closeWindow(context.destinationLabel);
			let status: string | undefined;
			void recoverAgentChatDraftMove({ transfer, intent }).then((receipt) => {
				status = receipt.status;
			});
			// Until then the Space opened for the move waits with it.
			expect(context.closeWindow).not.toHaveBeenCalled();
			await vi.waitFor(() => expect(status).toBe("aborted"));
			expect(context.source.getState().chatDraftMoves).toEqual({});
			expect(context.source.getState().chatDrafts[identity.agentId]).toBe(
				before,
			);
			expect(api.getPanel(panelId)).toBeDefined();
			context.source.getState().updateChatDraft(identity, (draft) => draft);
			// The Space was kept for the move only: still empty, it goes with it.
			expect(
				context.source
					.getState()
					.spaces.some((space) => space.id === context.destinationId),
			).toBe(false);
			expect(context.closeWindow.mock.calls).toEqual([[context.destinationId]]);
			// The Space's watcher stops with the move it waited for.
			expect(following.size).toBe(whilePending - 1);
		} finally {
			await vi.advanceTimersByTimeAsync(240_001);
			followed.mockRestore();
			log.mockRestore();
		}
	},
);

it("a pending move whose pane is in neither Space keeps its draft when it is checked after the new window closed", async () => {
	const api = source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	context.drop = "all";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const pending = popOutPanels("source", [panelId]);
	try {
		await vi.waitFor(() =>
			expect(context.commands.map((command) => command.step)).toContain(
				"stage",
			),
		);
		await vi.advanceTimersByTimeAsync(240_002);
		expect(await pending).toBeNull();
		const { transfer } =
			context.source.getState().chatDraftMoves[identity.agentId];
		// The pane was closed meanwhile: it did not go to the new window.
		const pane = api.getPanel(panelId);
		if (!pane) throw new Error("the pane left its Space");
		api.removePanel(pane);
		context.source.getState().saveLayout("source", api.toJSON());
		closeWindow(context.destinationLabel);
		let status: string | undefined;
		void recoverAgentChatDraftMove({ transfer, intent: "finish" }).then(
			(receipt) => {
				status = receipt.status;
			},
		);
		await vi.waitFor(() => expect(status).toBe("aborted"));
		// The words are not dropped, and the chat takes more of them.
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
		context.source.getState().updateChatDraft(identity, (draft) => draft);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

const second = {
	...identity,
	agentId: "second-chat",
	interactionSessionId: "second-conversation",
};
const secondPanelId = `agent:${second.agentId}`;
/** A second chat pane beside the first, with words of its own. */
function secondChat(api: DockviewApi) {
	context.source.setState((state) => ({
		agents: [
			...state.agents,
			{
				...state.agents[0],
				id: second.agentId,
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: second.backendProfileId,
					interactionSessionId: second.interactionSessionId,
				},
			},
		],
	}));
	api.addPanel({
		id: secondPanelId,
		component: "agent",
		title: "Second",
		params: { agentRef: { agentId: second.agentId } },
	});
	context.source.getState().saveLayout("source", api.toJSON());
	context.source
		.getState()
		.updateChatDraft(second, () => ({ text: "둘째 초안", attachments: [] }));
}

it("two panes: a new window that closes after it took the first draft leaves each draft with its pane", async () => {
	const api = source();
	secondChat(api);
	const before = context.source.getState().chatDrafts;
	context.closesAt = "stage";
	context.closesAfter = 1;
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let moved: string | null | undefined;
	const pending = popOutPanels("source", [panelId, secondPanelId]).then(
		(result) => {
			moved = result;
		},
	);
	try {
		await vi.waitFor(() => expect(moved).toBeNull());
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"stage",
			"abort",
			"abort",
		]);
		// Neither move is left to settle: not the one that window had taken.
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts).toEqual(before);
		expect(api.getPanel(panelId)).toBeDefined();
		expect(api.getPanel(secondPanelId)).toBeDefined();
		expect(
			context.source
				.getState()
				.spaces.some((space) => space.id === context.destinationId),
		).toBe(false);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		log.mockRestore();
	}
});

it("two panes: a new window that closes after it confirmed the first draft leaves no move to settle", async () => {
	const api = source();
	secondChat(api);
	context.closesAt = "commit";
	context.closesAfter = 1;
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let moved: string | null | undefined;
	const pending = popOutPanels("source", [panelId, secondPanelId]).then(
		(result) => {
			moved = result;
		},
	);
	try {
		await vi.waitFor(() => expect(moved).toBeNull());
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"stage",
			"commit",
			"commit",
		]);
		// Both panes left with their drafts, the second unconfirmed.
		for (const agentId of [identity.agentId, second.agentId]) {
			expect(context.source.getState().chatDraftMoves[agentId].role).toBe(
				"departed",
			);
			expect(context.source.getState().chatDrafts[agentId]).toBeUndefined();
		}
		expect(api.getPanel(panelId)).toBeUndefined();
		expect(api.getPanel(secondPanelId)).toBeUndefined();
		expect(failuresSaid()).toEqual([]);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		log.mockRestore();
	}
});

it("a move whose pane left ends when it is checked after the new window closed", async () => {
	source();
	context.drop = "commit";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const pending = popOutPanels("source", [panelId]);
	try {
		await vi.waitFor(() =>
			expect(context.commands.map((command) => command.step)).toContain(
				"commit",
			),
		);
		await vi.advanceTimersByTimeAsync(120_001);
		expect(await pending).toBeNull();
		const { transfer } =
			context.source.getState().chatDraftMoves[identity.agentId];
		closeWindow(context.destinationLabel);
		let status: string | undefined;
		void recoverAgentChatDraftMove({ transfer, intent: "finish" }).then(
			(receipt) => {
				status = receipt.status;
			},
		);
		await vi.waitFor(() => expect(status).toBe("committed"));
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("departed");
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		// The Space holds the pane: it stays.
		expect(
			context.source
				.getState()
				.spaces.some((space) => space.id === context.destinationId),
		).toBe(true);
		expect(context.closeWindow).not.toHaveBeenCalled();
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

it("a move that another failure left pending still waits to be checked", async () => {
	source();
	context.drop = "all";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const pending = popOutPanels("source", [panelId]);
	try {
		await vi.waitFor(() =>
			expect(context.commands.map((command) => command.step)).toContain(
				"stage",
			),
		);
		await vi.advanceTimersByTimeAsync(240_002);
		expect(await pending).toBeNull();
		const { transfer } =
			context.source.getState().chatDraftMoves[identity.agentId];
		// The window is open and does not answer: nothing says the move is over.
		let failure: unknown;
		void recoverAgentChatDraftMove({ transfer, intent: "cancel" }).catch(
			(error) => {
				failure = error;
			},
		);
		await vi.advanceTimersByTimeAsync(119_000);
		expect(failure).toBeUndefined();
		await vi.advanceTimersByTimeAsync(1_001);
		expect(String(failure)).toContain("response timed out");
		// Nor is it ended for another transfer of the same chat.
		expect(
			await endAgentChatDraftMoveWithoutDestination({
				...transfer,
				id: crypto.randomUUID(),
			}),
		).toBeUndefined();
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("source");
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

it.each(["pane:opaque", "launcher:slot", "agent:old-owner"])(
	"popout transfers the current reference behind %s",
	async (id) => {
		const api = source(id, { agentRef: { agentId: identity.agentId } });
		const before = context.source.getState().chatDrafts[identity.agentId];
		expect(await popOutPanels("source", [id])).toBe(context.destinationId);
		expect(context.destination.getState().chatDrafts[identity.agentId]).toEqual(
			before,
		);
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(api.getPanel(id)).toBeUndefined();
		expect(context.destinationApi.getPanel(id)!.params?.agentRef).toEqual({
			agentId: identity.agentId,
		});
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
	},
);

it.each([null, {}, { agentId: "" }, { agentId: "missing" }])(
	"does not guess a chat recipient for explicit reference %j",
	async (agentRef) => {
		source(panelId, { agentRef });
		const before = context.source.getState().chatDrafts[identity.agentId];
		expect(await popOutPanels("source", [panelId])).toBe(context.destinationId);
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
		expect(context.destination.getState().chatDrafts).toEqual({});
		expect(context.commands).toEqual([]);
	},
);

it.each(["before-stage", "after-stage"])(
	"preserves the source when its pane reference changes %s",
	async (phase) => {
		const api = source();
		const retarget = () =>
			api
				.getPanel(panelId)!
				.api.updateParameters({ agentRef: { agentId: "replacement" } });
		if (phase === "after-stage") context.afterStage = retarget;
		else {
			const open = context.open.getMockImplementation()!;
			context.open.mockImplementation(async (id: string) => {
				const opened = await open(id);
				retarget();
				return opened;
			});
		}
		const before = context.source.getState().chatDrafts[identity.agentId];
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		try {
			expect(await popOutPanels("source", [panelId])).toBeNull();
			expect(api.getPanel(panelId)).toBeDefined();
			expect(context.source.getState().chatDrafts[identity.agentId]).toBe(
				before,
			);
			expect(context.source.getState().chatDraftMoves).toEqual({});
			expect(context.destination.getState().chatDrafts).toEqual({});
			expect(context.commands.map((command) => command.step)).toEqual(
				phase === "after-stage" ? ["stage", "abort"] : [],
			);
		} finally {
			log.mockRestore();
		}
	},
);

it("does not remove the source if its conversation changes after staging, and releases the unchanged draft after abort acknowledgement", async () => {
	const api = source();
	context.afterStage = () =>
		context.source.setState((state) => ({
			agents: state.agents.map((agent) => ({
				...agent,
				sessionId: "replacement",
			})),
		}));
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await popOutPanels("source", [panelId])).toBeNull();
		expect(api.getPanel(panelId)).toBeDefined();
		expect(context.source.getState().chatDrafts[identity.agentId][key]).toEqual(
			{ text: "한글 초안\n ", attachments: [image] },
		);
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.destination.getState().chatDrafts).toEqual({});
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"abort",
		]);
	} finally {
		log.mockRestore();
	}
});

it("retains a locked source copy after a committed destination response is lost without resending the move", async () => {
	source();
	context.drop = "commit";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const pending = popOutPanels("source", [panelId]);
	try {
		await vi.waitFor(() =>
			expect(context.commands.map((command) => command.step)).toContain(
				"commit",
			),
		);
		await vi.advanceTimersByTimeAsync(120_001);
		expect(await pending).toBeNull();
		expect(
			context.source.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
		expect(
			context.destination.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
		expect(() =>
			context.source.getState().updateChatDraft(identity, (draft) => draft),
		).toThrow("moving");
		context.destination.getState().updateChatDraft(identity, (draft) => ({
			...draft,
			text: "수신 후 편집",
		}));
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
		expect(
			context.source
				.getState()
				.spaces.some((space) => space.id === context.destinationId),
		).toBe(true);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		log.mockRestore();
	}
});

it("keeps staged bytes inert if the destination pane was retargeted, then recovers the same transfer", async () => {
	const id = panelId;
	source(id, { agentRef: { agentId: identity.agentId } });
	context.afterRecovery = () =>
		context.destinationApi
			.getPanel(id)!
			.api.updateParameters({ agentRef: { agentId: "replacement" } });
	const before = context.source.getState().chatDrafts[identity.agentId];
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await popOutPanels("source", [id])).toBeNull();
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
		expect(context.destination.getState().chatDrafts).toEqual({});
		expect(() =>
			context.source.getState().updateChatDraft(identity, (draft) => draft),
		).toThrow("moving");
		const { transfer } =
			context.source.getState().chatDraftMoves[identity.agentId];
		expect(
			context.destination.getState().chatDraftMoveReceipts[transfer.id].status,
		).toBe("staged");
		context.afterRecovery = null;
		const receipt = await recoverAgentChatDraftMove({
			transfer,
			intent: "finish",
		});
		expect(receipt.status).toBe("committed");
		expect(context.destination.getState().chatDrafts[identity.agentId]).toEqual(
			before,
		);
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(
			new Set(context.commands.map((command) => command.transfer.id)),
		).toEqual(new Set([transfer.id]));
	} finally {
		log.mockRestore();
	}
});

/** What a look at the saved layouts answers when the stored value is `saved`. */
const lookAt =
	(saved: () => unknown) =>
	(_name: string, reader: (current: never) => unknown) =>
		Promise.resolve(reader(saved() as never));
const savedNow = () =>
	JSON.parse(localStorage.getItem(DURABLE_APP_STORE_NAME) ?? "null") as {
		state: { layouts: Record<string, unknown> };
	};

it("waits for the layout the source saved when the new window's read of the store misses it", async () => {
	const api = source();
	const layoutBefore = context.source.getState().layouts.source;
	// The new window took its turn at the store before the source's save
	// showed there: its first look still sees the layouts from before the move,
	// its second the pane in both Spaces, its third the save.
	context.staleReads = 1;
	const looks = vi
		.spyOn(durableAppStorage, "query")
		.mockImplementationOnce(
			lookAt(() => ({ state: { layouts: { source: layoutBefore } } })),
		)
		.mockImplementationOnce(
			lookAt(() => {
				const saved = savedNow();
				return {
					state: { layouts: { ...saved.state.layouts, source: layoutBefore } },
				};
			}),
		);
	const before = context.source.getState().chatDrafts[identity.agentId];
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await popOutPanels("source", [panelId])).toBe(context.destinationId);
		expect(log).not.toHaveBeenCalled();
		expect(looks).toHaveBeenCalledTimes(3);
		// One reader for every look: the store keeps its answer by reader.
		expect(new Set(looks.mock.calls.map(([, reader]) => reader)).size).toBe(1);
	} finally {
		log.mockRestore();
		looks.mockRestore();
	}
	expect(context.destination.getState().chatDrafts[identity.agentId]).toEqual(
		before,
	);
	expect(
		context.source.getState().chatDrafts[identity.agentId],
	).toBeUndefined();
	expect(api.getPanel(panelId)).toBeUndefined();
	expect(context.destinationApi.getPanel(panelId)).toBeDefined();
	expect(context.commands.map((command) => command.step)).toEqual([
		"stage",
		"commit",
	]);
});

it("refuses a commit whose saved layout never shows, and the same transfer can still be finished", async () => {
	source();
	const layoutBefore = context.source.getState().layouts.source;
	context.staleReads = Number.POSITIVE_INFINITY;
	const looks = vi
		.spyOn(durableAppStorage, "query")
		.mockImplementation(
			lookAt(() => ({ state: { layouts: { source: layoutBefore } } })),
		);
	const before = context.source.getState().chatDrafts[identity.agentId];
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let settled = false;
	const pending = popOutPanels("source", [panelId]).finally(() => {
		settled = true;
	});
	try {
		await vi.waitFor(() => expect(looks).toHaveBeenCalled());
		await vi.advanceTimersByTimeAsync(9_000);
		expect(settled).toBe(false);
		await vi.advanceTimersByTimeAsync(1_100);
		expect(await pending).toBeNull();
		expect(String(log.mock.calls[0]?.[1])).toContain("recipient changed");
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
		expect(context.destination.getState().chatDrafts).toEqual({});
		const { transfer } =
			context.source.getState().chatDraftMoves[identity.agentId];
		context.staleReads = 0;
		looks.mockRestore();
		const receipt = await recoverAgentChatDraftMove({
			transfer,
			intent: "finish",
		});
		expect(receipt.status).toBe("committed");
		expect(context.destination.getState().chatDrafts[identity.agentId]).toEqual(
			before,
		);
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		looks.mockRestore();
		log.mockRestore();
	}
});

it("refuses at once when the saved layouts hold the moved pane in neither Space", async () => {
	source();
	context.staleReads = Number.POSITIVE_INFINITY;
	const looks = vi
		.spyOn(durableAppStorage, "query")
		.mockImplementation(lookAt(() => ({ state: { layouts: {} } })));
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await popOutPanels("source", [panelId])).toBeNull();
		expect(looks).toHaveBeenCalledOnce();
		expect(String(log.mock.calls[0]?.[1])).toContain("recipient changed");
	} finally {
		looks.mockRestore();
		log.mockRestore();
	}
});

/** A move left pending by a window that answered nothing, which then closed. */
async function pendingMoveOfClosedWindow() {
	context.drop = "all";
	const pending = popOutPanels("source", [panelId]);
	await vi.waitFor(() =>
		expect(context.commands.map((command) => command.step)).toContain("stage"),
	);
	await vi.advanceTimersByTimeAsync(240_002);
	expect(await pending).toBeNull();
	closeWindow(context.destinationLabel);
	return context.source.getState().chatDraftMoves[identity.agentId].transfer;
}

it.each(["stage", "commit"] as const)(
	"a move whose new window closed at %s has ended when the move returns, however slow the look at the saved layouts",
	async (step) => {
		source();
		context.closesAt = step;
		vi.useFakeTimers();
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		const look = durableAppStorage.read.bind(durableAppStorage);
		const looks = vi
			.spyOn(durableAppStorage, "read")
			.mockImplementation(
				async (name: string, reader: (current: never) => unknown) => {
					await new Promise((resolve) => setTimeout(resolve, 300));
					return look(name, reader as never);
				},
			);
		let moved: string | null | undefined;
		const pending = popOutPanels("source", [panelId]).then((result) => {
			moved = result;
		});
		try {
			await vi.waitFor(() => expect(moved).toBeNull());
			expect(
				pendingAgentChatDraftMoves(
					context.source.getState().chatDraftMoves,
					"source",
				),
			).toEqual([]);
		} finally {
			looks.mockRestore();
			await vi.advanceTimersByTimeAsync(240_001);
			await pending;
			log.mockRestore();
		}
	},
);

it("a pane saved in a Space this window does not list keeps its draft here", async () => {
	source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const looks = vi.spyOn(durableAppStorage, "read");
	try {
		const transfer = await pendingMoveOfClosedWindow();
		looks.mockImplementation(
			lookAt(() => ({
				state: {
					layouts: {
						[context.destinationId]: context.source.getState().layouts.source,
					},
				},
			})),
		);
		context.source.setState((state) => ({
			spaces: state.spaces.filter(({ id }) => id !== context.destinationId),
		}));
		expect(
			(await recoverAgentChatDraftMove({ transfer, intent: "finish" })).status,
		).toBe("aborted");
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
	} finally {
		looks.mockRestore();
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

it("a move that ended while the saved layouts were read stays as it ended", async () => {
	source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const looks = vi.spyOn(durableAppStorage, "read");
	try {
		const transfer = await pendingMoveOfClosedWindow();
		looks.mockImplementation((name, reader) => {
			// Ended meanwhile, with the draft kept.
			context.source.getState().applyChatDraftMove({
				action: "release",
				transfer,
				receipt: {
					kind: "draft_move",
					id: transfer.id,
					digest: transfer.digest,
					status: "aborted",
				},
			});
			return lookAt(() => ({
				state: {
					layouts: {
						[context.destinationId]: context.source.getState().layouts.source,
					},
				},
			}))(name, reader as never) as never;
		});
		expect(
			await endAgentChatDraftMoveWithoutDestination(transfer),
		).toBeUndefined();
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
	} finally {
		looks.mockRestore();
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

it("saved layouts that cannot be read leave the move to be checked again", async () => {
	source();
	const before = context.source.getState().chatDrafts[identity.agentId];
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const looks = vi.spyOn(durableAppStorage, "read");
	try {
		const transfer = await pendingMoveOfClosedWindow();
		looks.mockRejectedValueOnce(new Error("not now"));
		await expect(
			recoverAgentChatDraftMove({ transfer, intent: "finish" }),
		).rejects.toThrow("sent to is closed");
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("source");
		expect(
			(await recoverAgentChatDraftMove({ transfer, intent: "finish" })).status,
		).toBe("aborted");
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toBe(before);
	} finally {
		looks.mockRestore();
		await vi.advanceTimersByTimeAsync(240_001);
		log.mockRestore();
	}
});

it("a pane moved into a Space this window can show keeps its draft here when that Space's window closed", async () => {
	const api = source();
	context.source.setState((state) => ({
		spaces: [...state.spaces, { id: "target", name: "Target" }],
	}));
	await context.open("target");
	const before = context.source.getState().chatDrafts[identity.agentId];
	context.closesAt = "commit";
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	let ended = false;
	const pending = movePanelsToDesktop(
		[{ panelId, fromDesktopId: "source" }],
		"target",
	).finally(() => {
		ended = true;
	});
	try {
		await vi.waitFor(() => expect(ended).toBe(true));
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
		// The pane is in the other Space, which this window shows next: its
		// words wait there for it, and no move is left to settle.
		expect(api.getPanel(panelId)).toBeUndefined();
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toEqual(
			before,
		);
		context.source
			.getState()
			.updateChatDraft(identity, (draft) => ({ ...draft, text: "이어서" }));
	} finally {
		await vi.advanceTimersByTimeAsync(240_001);
		await pending.catch(() => undefined);
		log.mockRestore();
	}
});

it.each([panelId, "pane:opaque"])(
	"ordinary source-initiated moves transfer %s before removing the source pane",
	async (id) => {
		const api = source(id, { agentRef: { agentId: identity.agentId } });
		context.source.setState((state) => ({
			spaces: [...state.spaces, { id: "target", name: "Target" }],
		}));
		await context.open("target");
		const receipt = await movePanelsToDesktop(
			[{ panelId: id, fromDesktopId: "source" }],
			"target",
		);
		expect(receipt.movedPanelIds).toEqual([id]);
		expect(
			context.destination.getState().chatDrafts[identity.agentId][key],
		).toEqual({ text: "한글 초안\n ", attachments: [image] });
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(api.getPanel(id)).toBeUndefined();
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
		// Every window gets the time a loading one needs, once for the whole move.
		const rest = expect.any(Number);
		expect(context.patience).toEqual([
			{ wait: "ready", ms: 30_000 },
			{ wait: "owner", ms: rest },
			// Asked again last, before the draft is sent to it.
			{ wait: "again", windowLabel: context.destinationLabel, ms: rest },
		]);
		for (const { ms } of context.patience.slice(1)) {
			expect(ms).toBeGreaterThan(20_000);
			expect(ms).toBeLessThanOrEqual(30_000);
		}
	},
);

it.each([
	["is gone", "closedBeforeDraft"],
	["loaded its page again", "reloadedBeforeDraft"],
] as const)(
	"an open destination that %s before the draft is sent gets nothing, and the pane stays",
	async (_what, how) => {
		const api = source();
		context.source.setState((state) => ({
			spaces: [...state.spaces, { id: "target", name: "Target" }],
		}));
		await context.open("target");
		const before = context.source.getState().chatDrafts[identity.agentId];
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		try {
			context[how] = true;
			const receipt = await movePanelsToDesktop(
				[{ panelId, fromDesktopId: "source" }],
				"target",
			);
			expect(receipt.movedPanelIds).toEqual([]);
		} finally {
			log.mockRestore();
		}
		expect(context.commands).toEqual([]);
		expect(context.source.getState().chatDraftMoves).toEqual({});
		expect(context.source.getState().chatDrafts[identity.agentId]).toEqual(
			before,
		);
		expect(api.getPanel(panelId)).toBeDefined();
	},
);

it("return popout awaits the destination draft receipt before removing its Space and closing the source window", async () => {
	source();
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
	});
	await context.open("origin");
	context.closed.mockImplementation(async () => {
		expect(
			context.destination.getState().chatDrafts[identity.agentId][key],
		).toEqual({ text: "한글 초안\n ", attachments: [image] });
		expect(
			context.source.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
		]);
	});
	expect(await returnPopoutPanels("source")).toBe(true);
	expect(context.closed).toHaveBeenCalledOnce();
	expect(
		context.source.getState().spaces.some((space) => space.id === "source"),
	).toBe(false);
});

it("return says so at the pane, and keeps its Space and pane, when the move back cannot be made", async () => {
	const api = source();
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
	});
	await context.open("origin");
	const before = context.source.getState().chatDrafts[identity.agentId];
	// The window that shows the origin is gone before the draft is sent.
	context.closedBeforeDraft = true;
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await returnPopoutPanels("source")).toBe(false);
	} finally {
		log.mockRestore();
	}
	expect(context.closed).not.toHaveBeenCalled();
	expect(
		context.source.getState().spaces.some((space) => space.id === "source"),
	).toBe(true);
	expect(api.getPanel(panelId)).toBeDefined();
	expect(context.source.getState().chatDrafts[identity.agentId]).toEqual(
		before,
	);
	expect(context.commands).toEqual([]);
	expect(failuresSaid().map((toast) => toast.paneId)).toEqual([panelId]);
});

it("a popout window asked to close stays open, and says so at the pane, when the move back is refused", async () => {
	const api = source("term:x", { sessionId: "x" }, "terminal");
	context.source.setState((state) => ({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
		layouts: { ...state.layouts, origin: "not a layout" },
	}));
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(popoutWindowStays("source")).toBe(true);
	expect(context.closed).not.toHaveBeenCalled();
	expect(api.getPanel("term:x")).toBeDefined();
	expect(
		context.source.getState().spaces.some((space) => space.id === "source"),
	).toBe(true);
	expect(failuresSaid().map((toast) => toast.paneId)).toEqual(["term:x"]);
});

it("a popout window with no panes to return closes", async () => {
	dock("source");
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
	});
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(popoutWindowStays("source")).toBe(false);
	expect(failuresSaid()).toEqual([]);
});

it("a popout window whose Space is gone closes", async () => {
	// Its panes are still on screen, and belong to no Space.
	const api = source("term:x", { sessionId: "x" }, "terminal");
	context.source.setState({ spaces: [{ id: "origin", name: "Origin" }] });
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(api.getPanel("term:x")).toBeDefined();
	expect(popoutWindowStays("source")).toBe(false);
});

it("a window that shows a regular Space is not kept open by its panes", async () => {
	source("term:x", { sessionId: "x" }, "terminal");
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(popoutWindowStays("source")).toBe(false);
});

it("a popout window closes with the panes that went back", async () => {
	source("term:x", { sessionId: "x" }, "terminal");
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
	});
	expect(await returnPopoutPanels("source")).toBe(true);
	expect(popoutWindowStays("source")).toBe(false);
	// The return asks once for the window that showed them to close.
	expect(context.closed).toHaveBeenCalledOnce();
	expect(
		context.source.getState().spaces.some((space) => space.id === "source"),
	).toBe(false);
});

it("a return asked for again while the panes are on their way joins the first", async () => {
	source("term:x", { sessionId: "x" }, "terminal");
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
	});
	// The closing window, and the pane menu's return.
	const asked = [returnPopoutPanels("source"), returnPopoutPanels("source")];
	expect(await asked[1]).toBe(true);
	expect(await asked[0]).toBe(true);
	expect(context.closed).toHaveBeenCalledOnce();
	// The next return starts anew, and finds nothing left.
	expect(await returnPopoutPanels("source")).toBe(false);
});

it("a popout window that still has a draft move to settle stays open", async () => {
	dock("source");
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
		chatDraftMoves: {
			[identity.agentId]: {
				role: "source",
				transfer: {
					source: { desktopId: "source", paneId: panelId },
					destination: { desktopId: "origin" },
				},
			} as never,
		},
	});
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(popoutWindowStays("source")).toBe(true);
	expect(context.closed).not.toHaveBeenCalled();
});

it("a return that ends in an error is logged, and lets a window that shows no pane any more close", async () => {
	const api = source("term:x", { sessionId: "x" }, "terminal");
	const { removeSpace } = context.source.getState();
	context.source.setState({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
		// The panes go back, and then their Space cannot be removed.
		removeSpace: () => {
			throw new Error("the Space was not removed");
		},
	});
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		expect(await returnPopoutPanels("source")).toBe(false);
		expect(log).toHaveBeenCalledWith(
			"[pane return:source]",
			expect.objectContaining({ message: "the Space was not removed" }),
		);
	} finally {
		log.mockRestore();
		context.source.setState({ removeSpace });
	}
	expect(api.getPanel("term:x")).toBeUndefined();
	expect(popoutWindowStays("source")).toBe(false);
});

it("a pane left in its popout Space by a move back that was refused comes back in that window at the next start", async () => {
	source("term:x", { sessionId: "x" }, "terminal");
	context.source.setState((state) => ({
		spaces: [
			{ id: "source", name: "Popout", kind: "popout", originSpaceId: "origin" },
			{ id: "origin", name: "Origin" },
		],
		layouts: { ...state.layouts, origin: "not a layout" },
	}));
	// The window would stay; a quit closes it all the same, with the pane
	// still saved in its Space.
	expect(await returnPopoutPanels("source")).toBe(false);
	expect(popoutWindowStays("source")).toBe(true);
	expect(
		panelsFromLayout(context.source.getState().layouts.source).map(
			(panel) => panel.id,
		),
	).toEqual(["term:x"]);

	// The next start: the main window is the only one, and opens that window
	// without taking the keyboard.
	context.open.mockReset().mockResolvedValue(true);
	await reopenPopoutWindows();
	expect(context.open.mock.calls).toEqual([
		["source", "Popout", { focus: false }],
	]);
});

/** A pane in the new window whose draft is still arriving: the window refused
 * the commit because its read missed the save, and the save showed afterwards. */
async function arrivingDraft() {
	const api = source();
	context.staleReads = Number.POSITIVE_INFINITY;
	const looks = vi
		.spyOn(durableAppStorage, "query")
		.mockImplementation(lookAt(() => ({ state: { layouts: {} } })));
	try {
		expect(await popOutPanels("source", [panelId])).toBeNull();
	} finally {
		looks.mockRestore();
	}
	// The pane went to the new window: nothing says that it stayed.
	expect(failuresSaid()).toEqual([]);
	await new Promise((resolve) => setTimeout(resolve, 0));
	context.staleReads = 0;
	context.label = context.destinationLabel;
	await recoverCurrentDurableStoreProjection();
	expect(context.destinationApi.getPanel(panelId)).toBeDefined();
	expect(
		context.destination.getState().chatDraftMoves[identity.agentId].role,
	).toBe("destination");
	context.label = "main";
	cleanups.push(
		subscribeAgentSessionWindowCommands(executeAgentSessionWindowCommand),
	);
	return { api, popout: context.destinationId };
}

it("return confirms a draft that is still arriving, then moves the pane and the draft back", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		const { api, popout } = await arrivingDraft();
		log.mockClear();
		// "Return", pressed in the new window.
		context.label = context.destinationLabel;
		const returned = await returnPopoutPanels(popout);
		expect(log.mock.calls.map((call) => call.map(String).join(" "))).toEqual(
			[],
		);
		expect(returned).toBe(true);
		expect(context.source.getState().chatDrafts[identity.agentId][key]).toEqual(
			{ text: "한글 초안\n ", attachments: [image] },
		);
		expect(
			context.destination.getState().chatDrafts[identity.agentId],
		).toBeUndefined();
		expect(api.getPanel(panelId)).toBeDefined();
		expect(context.destinationApi.getPanel(panelId)).toBeUndefined();
		for (const window of [context.source, context.destination])
			expect(
				Object.values(window.getState().chatDraftMoves).filter(
					(move) => move.role !== "departed",
				),
			).toEqual([]);
		// The fixture's Space actions write to the first window's store.
		expect(
			context.source.getState().spaces.some((space) => space.id === popout),
		).toBe(false);
		// The first transfer is confirmed, then a second one carries the draft back.
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
			undefined,
			"status",
			"commit",
			"stage",
			"commit",
		]);
		const ids = context.commands.map((command) => command.transfer.id);
		expect(new Set(ids.slice(0, 5)).size).toBe(1);
		expect(ids[5]).not.toBe(ids[0]);
		expect(ids[6]).toBe(ids[5]);
	} finally {
		log.mockRestore();
	}
});

it("a draft that arrived with its pane becomes this window's when the window it came from has closed", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		await arrivingDraft();
		const { transfer } =
			context.destination.getState().chatDraftMoves[identity.agentId];
		closeWindow("main");
		// "Check move", pressed in the new window.
		context.label = context.destinationLabel;
		const receipt = await recoverAgentChatDraftMove({
			transfer,
			intent: "finish",
		});
		expect(receipt.status).toBe("committed");
		expect(
			context.destination.getState().chatDrafts[identity.agentId][key],
		).toEqual({ text: "한글 초안\n ", attachments: [image] });
		expect(
			context.destination.getState().chatDraftMoves[identity.agentId],
		).toBeUndefined();
		context.destination
			.getState()
			.updateChatDraft(identity, (draft) => ({ ...draft, text: "이어서" }));
	} finally {
		log.mockRestore();
	}
});

it("a draft whose pane this window was given but does not show yet waits, and is not dropped", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		await arrivingDraft();
		const { transfer } =
			context.destination.getState().chatDraftMoves[identity.agentId];
		closeWindow("main");
		// "Check move", pressed in the new window while its reads of the store
		// miss the pane again.
		context.label = context.destinationLabel;
		context.staleReads = Number.POSITIVE_INFINITY;
		const looks = vi
			.spyOn(durableAppStorage, "query")
			.mockImplementation(lookAt(() => ({ state: { layouts: {} } })));
		try {
			await expect(
				recoverAgentChatDraftMove({ transfer, intent: "finish" }),
			).rejects.toThrow("recipient changed");
		} finally {
			looks.mockRestore();
		}
		expect(
			context.destination.getState().chatDraftMoves[identity.agentId].role,
		).toBe("destination");
		// Once it shows the pane, the same press ends the move.
		context.staleReads = 0;
		const receipt = await recoverAgentChatDraftMove({
			transfer,
			intent: "finish",
		});
		expect(receipt.status).toBe("committed");
		expect(
			context.destination.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
	} finally {
		log.mockRestore();
	}
});

it("a draft sent to this window before its page loaded again is not ended here", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const flushes = vi.spyOn(durableAppStorage, "flush");
	try {
		await arrivingDraft();
		const { transfer } =
			context.destination.getState().chatDraftMoves[identity.agentId];
		closeWindow("main");
		context.label = context.destinationLabel;
		flushes.mockClear();
		await expect(
			recoverAgentChatDraftMove({
				transfer: {
					...transfer,
					destination: {
						...transfer.destination,
						windowGeneration: "before-reload",
					},
				},
				intent: "finish",
			}),
		).rejects.toThrow("owner changed");
		// Refused before the store is read for it.
		expect(flushes).not.toHaveBeenCalled();
		expect(
			context.destination.getState().chatDraftMoves[identity.agentId].role,
		).toBe("destination");
	} finally {
		flushes.mockRestore();
		log.mockRestore();
	}
});

it("a draft whose pane stayed in the window that closed is not kept where it was sent", async () => {
	source();
	const layoutBefore = context.source.getState().layouts.source;
	// The window the draft came from closes once the copy is staged here, and
	// the saved layouts go on showing the pane in its Space.
	context.afterStage = () => closeWindow("main");
	const looks = vi
		.spyOn(durableAppStorage, "query")
		.mockImplementation(
			lookAt(() => ({ state: { layouts: { source: layoutBefore } } })),
		);
	vi.useFakeTimers();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	const pending = popOutPanels("source", [panelId]);
	try {
		await vi.waitFor(() =>
			expect(
				context.destination.getState().chatDraftMoves[identity.agentId]?.role,
			).toBe("destination"),
		);
		const { transfer } =
			context.destination.getState().chatDraftMoves[identity.agentId];
		// "Check move", pressed in the new window.
		context.label = context.destinationLabel;
		let status: string | undefined;
		void recoverAgentChatDraftMove({ transfer, intent: "finish" }).then(
			(receipt) => {
				status = receipt.status;
			},
		);
		// A save that shows late still counts, for as long as a commit waits.
		await vi.advanceTimersByTimeAsync(9_000);
		expect(status).toBeUndefined();
		await vi.advanceTimersByTimeAsync(1_100);
		expect(status).toBe("aborted");
		expect(
			context.destination.getState().chatDraftMoves[identity.agentId],
		).toBeUndefined();
		expect(context.destination.getState().chatDrafts).toEqual({});
		// The pane can come here later: a draft sent with it is taken.
		context.destination.getState().applyChatDraftMove({
			action: "stage",
			packet: { transfer: { ...transfer, id: crypto.randomUUID() }, drafts: {} },
		});
	} finally {
		context.label = "main";
		await vi.advanceTimersByTimeAsync(240_001);
		await pending;
		looks.mockRestore();
		log.mockRestore();
	}
});

it("return moves nothing while the arriving draft cannot be confirmed", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		const { popout } = await arrivingDraft();
		log.mockClear();
		// The new window's reads miss the save again.
		context.staleReads = Number.POSITIVE_INFINITY;
		const looks = vi
			.spyOn(durableAppStorage, "query")
			.mockImplementation(lookAt(() => ({ state: { layouts: {} } })));
		try {
			context.label = context.destinationLabel;
			expect(await returnPopoutPanels(popout)).toBe(false);
			expect(looks).toHaveBeenCalledOnce();
		} finally {
			looks.mockRestore();
		}
		expect(String(log.mock.calls[0]?.[0])).toBe(`[pane return:${popout}]`);
		// No second transfer began, and both copies of the draft are kept.
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
			undefined,
			"status",
			"commit",
		]);
		expect(
			context.source.getState().chatDraftMoves[identity.agentId].role,
		).toBe("source");
		expect(
			context.source.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
		expect(
			context.destination.getState().chatDraftMoves[identity.agentId].role,
		).toBe("destination");
		expect(
			context.source.getState().spaces.some((space) => space.id === popout),
		).toBe(true);
	} finally {
		log.mockRestore();
	}
});

it("return asks for a draft whose pane its window has not shown yet", async () => {
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		const { api, popout } = await arrivingDraft();
		log.mockClear();
		// The save has not shown in the new window: its Space is still empty.
		context.destinationApi.clear();
		context.label = context.destinationLabel;
		expect(await returnPopoutPanels(popout)).toBe(true);
		expect(log).not.toHaveBeenCalled();
		expect(api.getPanel(panelId)).toBeDefined();
		expect(
			context.source.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
	} finally {
		log.mockRestore();
	}
});

it("return is not held back by a draft whose pane never left the other window", async () => {
	source();
	const log = vi.spyOn(console, "error").mockImplementation(() => {});
	try {
		const popout = await popOutPanels("source", [panelId]);
		expect(popout).toBe(context.destinationId);
		await new Promise((resolve) => setTimeout(resolve, 0));
		cleanups.push(
			subscribeAgentSessionWindowCommands(executeAgentSessionWindowCommand),
		);
		// Another chat's draft was staged here, and its pane stayed where it was.
		const moved = context.commands[0]
			.transfer as unknown as AgentChatDraftTransfer;
		const transfer = {
			...moved,
			id: crypto.randomUUID(),
			target: {
				...moved.target,
				identity: { ...moved.target.identity, agentId: "other-chat" },
			},
			source: { ...moved.source, paneId: "agent:other-chat" },
		};
		const packet = { transfer, drafts: {} };
		context.source
			.getState()
			.applyChatDraftMove({ action: "begin", packet, expected: undefined });
		context.destination
			.getState()
			.applyChatDraftMove({ action: "stage", packet });
		context.label = context.destinationLabel;
		expect(await returnPopoutPanels(popout as string)).toBe(true);
		expect(log).not.toHaveBeenCalled();
		expect(
			context.source.getState().chatDrafts[identity.agentId][key].text,
		).toBe("한글 초안\n ");
		expect(
			context.destination.getState().chatDraftMoves["other-chat"].role,
		).toBe("destination");
		// Its move is asked about once, answers "staged", and is left alone.
		expect(context.commands.map((command) => command.step)).toEqual([
			"stage",
			"commit",
			undefined,
			"status",
			"stage",
			"commit",
		]);
	} finally {
		log.mockRestore();
	}
});

it.each(["stage", "all"])(
	"keeps source data when %s responses are lost and retains an unresolved destination for recovery",
	async (drop) => {
		const api = source();
		context.drop = drop;
		vi.useFakeTimers();
		const log = vi.spyOn(console, "error").mockImplementation(() => {});
		const pending = popOutPanels("source", [panelId]);
		try {
			await vi.waitFor(() =>
				expect(context.commands.map((command) => command.step)).toContain(
					"stage",
				),
			);
			await vi.advanceTimersByTimeAsync(240_002);
			expect(await pending).toBeNull();
			expect(api.getPanel(panelId)).toBeDefined();
			expect(
				context.source.getState().chatDrafts[identity.agentId][key],
			).toEqual({ text: "한글 초안\n ", attachments: [image] });
			expect(context.destination.getState().chatDrafts).toEqual({});
			expect(context.commands.map((command) => command.step)).toEqual([
				"stage",
				"abort",
			]);
			expect(
				Boolean(context.source.getState().chatDraftMoves[identity.agentId]),
			).toBe(drop === "all");
			expect(
				context.source
					.getState()
					.spaces.some((space) => space.id === context.destinationId),
			).toBe(drop === "all");
			// A move that leaves no Space closes the window it opened; one that
			// still has a draft to recover keeps both.
			expect(context.closeWindow.mock.calls).toEqual(
				drop === "all" ? [] : [[context.destinationId]],
			);
		} finally {
			await vi.advanceTimersByTimeAsync(240_001);
			await pending;
			log.mockRestore();
		}
	},
);
