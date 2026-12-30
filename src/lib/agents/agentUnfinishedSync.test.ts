import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import {
	unfinishedAgents,
	useAgentUnfinished,
} from "@/lib/agents/agentUnfinishedStore";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import {
	type AgentUnfinishedBackends,
	installAgentUnfinishedSync,
	UNFINISHED_RETRY_MS,
} from "@/lib/agents/agentUnfinishedSync";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";

function unfinishedEntry(
	agentId: string,
	overrides: Partial<AgentUnfinishedV1> = {},
): AgentUnfinishedV1 {
	return {
		agentId,
		episode: `rest:term:${agentId}:1`,
		trigger: "ended",
		worktree: { uncommittedFiles: 2, unpushedCommits: 0 },
		observedAtMs: 1_700_000_000_000,
		...overrides,
	};
}

describe("agentUnfinishedSync & store", () => {
	let stop: (() => void) | undefined;

	beforeEach(() => {
		vi.useFakeTimers();
		useStore.setState({ agents: [], projects: [] });
		useAgentUnfinished.setState({
			progress: new Map(),
			items: {},
			dismissing: {},
			dismissError: {},
		});
	});

	afterEach(() => {
		stop?.();
		stop = undefined;
		vi.unstubAllGlobals();
		vi.useRealTimers();
	});

	const item = {
		repository: "/repo/.git", lead: "lead", issue: "5212", state: "no_worker",
		claimedAtMs: 1, owner: null, evidence: [],
	} as const;
	const snapshot = { complete: true, items: [item] };
	const readProgress = () => vi.fn<NonNullable<AgentUnfinishedBackends["progress"]>>();
	const current = (profile = "local") =>
		useAgentUnfinished.getState().progress.get(profile)?.get(item.lead);
	function start(
		progress: ReturnType<typeof readProgress>,
		direct?: Pick<AgentUnfinishedBackends, "directRows" | "subscribeDirect">,
	) {
		let notify: AgentChangeListener = () => {};
		stop = installAgentUnfinishedSync({
			read: async () => new Map(), progress, ...direct,
			watch(listener) {
				notify = listener;
				return () => {};
			},
		});
		return notify;
	}

	it("reads once per visible Work backend, follows the watch and polls no faster than five minutes", async () => {
		const page = Object.assign(new EventTarget(), { visibilityState: "hidden" });
		vi.stubGlobal("document", page);
		const sidebar = useWindowSidebarStore.getState();
		sidebar.setTab("spaces");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" }), managedAgentFixture({ id: "other" })] });
		const progress = readProgress().mockResolvedValue(snapshot);
		const notify = start(progress);
		await vi.advanceTimersByTimeAsync(300_000);
		expect(progress).not.toHaveBeenCalled();
		sidebar.setTab("work");
		notify("local", []);
		await vi.advanceTimersByTimeAsync(300_000);
		expect(progress).not.toHaveBeenCalled();
		page.visibilityState = "visible";
		page.dispatchEvent(new Event("visibilitychange"));
		await vi.advanceTimersByTimeAsync(299_999);
		expect(progress).toHaveBeenCalledExactlyOnceWith("local");
		await vi.advanceTimersByTimeAsync(1);
		expect(progress).toHaveBeenCalledTimes(2);
		notify("local", ["worker"]);
		await vi.advanceTimersByTimeAsync(9_999);
		expect(progress).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(1);
		expect(progress).toHaveBeenCalledTimes(3);
		sidebar.setTab("spaces");
		notify("local");
		await vi.advanceTimersByTimeAsync(600_000);
		expect(progress).toHaveBeenCalledTimes(3);
	});

	it("coalesces a burst at ten seconds from the start, even if the first read takes time", async () => {
		useWindowSidebarStore.getState().setTab("work");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" })] });
		let resolve!: (result: typeof snapshot) => void;
		const progress = readProgress().mockResolvedValue(snapshot)
			.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
		const notify = start(progress);
		notify("local", ["worker"]);
		await vi.advanceTimersByTimeAsync(6_000);
		resolve(snapshot);
		await vi.advanceTimersByTimeAsync(3_999);
		notify("local");
		expect(progress).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(1);
		expect(progress).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(30_000);
		expect(progress).toHaveBeenCalledTimes(2);
		notify("local");
		expect(progress).toHaveBeenCalledTimes(3);
	});

	it("cancels the pending read when hidden, outside Work, on backend removal and on disposal", async () => {
		const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
		vi.stubGlobal("document", page);
		const sidebar = useWindowSidebarStore.getState();
		sidebar.setTab("work");
		// A direct conversation can come and go without starting app-store save timers.
		const row: DirectConversation = {
			key: "local dm", source: { profile: "local" }, conversation: "dm", kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: "lead" }],
			newest: { seq: 1, atMs: 1, author: "person", text: "", files: 0 },
			lastReadSeq: 1, unread: 0, notSent: false,
		};
		let rows = [row];
		let reconcile!: () => void;
		await vi.advanceTimersByTimeAsync(20_000);
		const progress = readProgress().mockResolvedValue(snapshot);
		const notify = start(progress, {
			directRows: () => rows,
			subscribeDirect(listener) {
				reconcile = listener;
				return () => {};
			},
		});
		await vi.advanceTimersByTimeAsync(0);
		const timers = vi.getTimerCount();
		expect(timers).toBe(1);
		notify("local");
		notify("local");
		expect(vi.getTimerCount()).toBe(timers + 1);
		page.visibilityState = "hidden";
		page.dispatchEvent(new Event("visibilitychange"));
		expect(vi.getTimerCount()).toBe(0);
		await vi.advanceTimersByTimeAsync(20_000);
		expect(progress).toHaveBeenCalledTimes(1);
		page.visibilityState = "visible";
		page.dispatchEvent(new Event("visibilitychange"));
		await vi.advanceTimersByTimeAsync(0);
		expect(progress).toHaveBeenCalledTimes(2);
		notify("local");
		sidebar.setTab("spaces");
		expect(vi.getTimerCount()).toBe(timers);
		sidebar.setTab("work");
		await vi.advanceTimersByTimeAsync(0);
		expect(progress).toHaveBeenCalledTimes(3);
		notify("local");
		rows = [];
		reconcile();
		expect(vi.getTimerCount()).toBe(0);
		await vi.advanceTimersByTimeAsync(10_000);
		expect(progress).toHaveBeenCalledTimes(3);
		rows = [row];
		reconcile();
		await vi.advanceTimersByTimeAsync(0);
		notify("local");
		stop?.();
		stop = undefined;
		expect(vi.getTimerCount()).toBe(0);
	});

	it("keeps the last read on failure, invents nothing and clears a returned claim", async () => {
		useWindowSidebarStore.getState().setTab("work");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" })] });
		const progress = readProgress()
			.mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValueOnce(snapshot)
			.mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValueOnce({ complete: false, items: [] })
			.mockResolvedValueOnce({ complete: true, items: [] });
		const notify = start(progress);
		await vi.advanceTimersByTimeAsync(0);
		expect(current()).toBeUndefined();
		for (const expected of [[item], [item], [item], undefined]) {
			notify("local");
			await vi.advanceTimersByTimeAsync(10_000);
			expect(current()).toEqual(expected);
		}
	});

	it("keeps namesake leads separate and stays quiet on a backend without progress", async () => {
		useWindowSidebarStore.getState().setTab("work");
		const local = managedAgentFixture({ id: "lead" });
		const remote = managedAgentFixture({ id: "lead", runtimeBinding: {
			schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh",
			backendProfileId: "server", hostId: "remote", sessionId: "s",
			workspaceId: "remote", createIdempotencyKey: "start", commandBridgeNonce: "test",
		} });
		useStore.setState({ agents: [local, remote] });
		const progress = readProgress().mockImplementation(async (profile) => {
			if (profile === "local") throw new DureBackendRequestError(
				"backend_transport_capability_missing", "missing", { kind: "transport" },
				{ capability: "work_claim.progress.v1" },
			);
			return snapshot;
		});
		const notify = start(progress);
		await vi.advanceTimersByTimeAsync(300_000);
		expect(progress.mock.calls.map(([profile]) => profile)).toEqual(["local", "server", "server"]);
		expect(current()).toBeUndefined();
		expect(current("server")).toEqual([item]);
		expect(unfinishedAgents(useAgentUnfinished.getState())).toEqual({ "server:lead": true });
		progress.mockResolvedValue({ complete: true, items: [{ ...item, issue: "9" }] });
		notify("local");
		await vi.advanceTimersByTimeAsync(0);
		expect(current()?.[0].issue).toBe("9");
		expect(current("server")?.[0].issue).toBe("5212");
		// The fallback read on the server and the local change each started
		// their own ten-second window. Only the server changed again.
		notify("server", ["worker"]);
		await vi.advanceTimersByTimeAsync(9_999);
		expect(current("server")?.[0].issue).toBe("5212");
		await vi.advanceTimersByTimeAsync(1);
		expect(current("server")?.[0].issue).toBe("9");
		expect(progress.mock.calls.slice(3)).toEqual([["local"], ["server"]]);
	});

	it("shows unstaffed claims when an upgraded backend first opens its feed without a change", async () => {
		useWindowSidebarStore.getState().setTab("work");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" })] });
		const missing = (capability: string) => new DureBackendRequestError(
			"backend_transport_capability_missing", "missing", { kind: "transport" }, { capability },
		);
		const progress = readProgress()
			.mockRejectedValueOnce(missing("work_claim.progress.v1"))
			.mockResolvedValue(snapshot);
		let upgraded!: () => void;
		stop = installAgentUnfinishedSync({
			read: vi.fn<AgentUnfinishedBackends["read"]>()
				.mockRejectedValueOnce(missing("agent_unfinished.v1"))
				.mockResolvedValue(new Map()),
			progress,
			watch(_listener, opened, withdrawn) {
				withdrawn("local");
				upgraded = () => opened("local");
				return () => {};
			},
		});
		await vi.advanceTimersByTimeAsync(300_000);
		expect(progress).toHaveBeenCalledExactlyOnceWith("local");
		expect(current()).toBeUndefined();

		upgraded();
		await vi.advanceTimersByTimeAsync(0);
		expect(current()).toEqual([item]);
		expect(unfinishedAgents(useAgentUnfinished.getState())).toEqual({ "local:lead": true });
	});

	it("does not apply a reply overtaken by a feed reconnect on the same profile", async () => {
		useWindowSidebarStore.getState().setTab("work");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" })] });
		let reconnect!: () => void;
		let resolve!: (result: typeof snapshot) => void;
		const pending = new Promise<typeof snapshot>((done) => { resolve = done; });
		const progress = readProgress().mockReturnValueOnce(pending).mockRejectedValueOnce(new Error("offline"));
		stop = installAgentUnfinishedSync({
			read: async () => new Map(), progress,
			watch(_listener, opened, withdrawn) {
				opened("local");
				reconnect = () => {
					withdrawn("local");
					opened("local");
				};
				return () => {};
			},
		});
		reconnect();
		expect(progress).toHaveBeenCalledTimes(1);
		resolve(snapshot);
		await vi.advanceTimersByTimeAsync(0);
		expect(progress).toHaveBeenCalledTimes(2);
		expect(current()).toBeUndefined();
	});

	it("drops a late backend answer and coalesces changes without overlapping reads", async () => {
		useWindowSidebarStore.getState().setTab("work");
		const lead = managedAgentFixture({ id: "lead" });
		useStore.setState({ agents: [lead] });
		let resolve!: (result: typeof snapshot) => void;
		const pending = new Promise<typeof snapshot>((done) => { resolve = done; });
		const progress = readProgress().mockReturnValueOnce(pending).mockRejectedValueOnce(new Error("offline"));
		const notify = start(progress);
		notify("local");
		notify("local", ["other"]);
		useStore.setState({ agents: [] });
		useStore.setState({ agents: [lead] });
		expect(progress).toHaveBeenCalledTimes(1);
		resolve(snapshot);
		await vi.advanceTimersByTimeAsync(0);
		expect(progress).toHaveBeenCalledTimes(2);
		expect(current()).toBeUndefined();
	});

	it("forgets a withdrawn profile even if the feed changed while hidden", async () => {
		const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
		vi.stubGlobal("document", page);
		useWindowSidebarStore.getState().setTab("work");
		useStore.setState({ agents: [managedAgentFixture({ id: "lead" })] });
		const notify = start(readProgress().mockResolvedValue(snapshot));
		await vi.advanceTimersByTimeAsync(0);
		expect(current()).toEqual([item]);
		page.visibilityState = "hidden";
		notify("local", ["lead"]);
		useStore.setState({ agents: [] });
		expect(current()).toBeUndefined();
	});

	it("reads initial batches, updates on targeted change events, and prunes removed agents", async () => {
		const a1 = managedAgentFixture({ id: "agent-1", name: "alpha" });
		const a2 = managedAgentFixture({ id: "agent-2", name: "beta" });
		useStore.setState({ agents: [a1, a2] });

		let notify: AgentChangeListener | undefined;
		const read = vi
			.fn<AgentUnfinishedBackends["read"]>()
			.mockResolvedValueOnce(new Map([["agent-1", unfinishedEntry("agent-1")]]))
			.mockResolvedValueOnce(new Map());

		stop = installAgentUnfinishedSync({
			read,
			watch: (listener) => {
				notify = listener;
				return () => {};
			},
			directRows: () => [],
		});

		await vi.advanceTimersByTimeAsync(0);
		expect(read).toHaveBeenCalledTimes(1);
		expect(
			useAgentUnfinished.getState().items[
				unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-1")
			]?.episode,
		).toBe("rest:term:agent-1:1");
		expect(
			useAgentUnfinished.getState().items[
				unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-2")
			],
		).toBeUndefined();

		// Targeted invalidation re-reads only agent-1 and clears its entry.
		notify?.(LOCAL_BACKEND_PROFILE, ["agent-1"]);
		await Promise.resolve();
		await Promise.resolve();
		expect(read).toHaveBeenLastCalledWith(LOCAL_BACKEND_PROFILE, ["agent-1"]);
		expect(
			useAgentUnfinished.getState().items[
				unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-1")
			],
		).toBeUndefined();

		// Removing an agent prunes its store entry, dismissing marker, and dismissError immediately.
		const removedKey = unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-2");
		useAgentUnfinished.setState({
			items: {
				...useAgentUnfinished.getState().items,
				[removedKey]: unfinishedEntry("agent-2"),
			},
			dismissing: { [removedKey]: "rest:term:agent-2:1" },
			dismissError: {
				[removedKey]: { episode: "rest:term:agent-2:1", message: "failed" },
			},
		});
		useStore.setState({ agents: [a1] });
		expect(useAgentUnfinished.getState().items[removedKey]).toBeUndefined();
		expect(useAgentUnfinished.getState().dismissing[removedKey]).toBeUndefined();
		expect(useAgentUnfinished.getState().dismissError[removedKey]).toBeUndefined();
	});

	it("degrades quietly on older backends lacking agent_unfinished.v1 and backs off on transport error", async () => {
		const a1 = managedAgentFixture({ id: "agent-1", name: "alpha" });
		useStore.setState({ agents: [a1] });

		let notify: AgentChangeListener | undefined;
		const read = vi
			.fn<AgentUnfinishedBackends["read"]>()
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					"backend_transport_capability_missing",
					"missing",
					{ kind: "transport" },
					{ capability: "agent_unfinished.v1" },
				),
			)
			.mockRejectedValueOnce(new Error("temporary disconnect"))
			.mockResolvedValueOnce(
				new Map([["agent-1", unfinishedEntry("agent-1")]]),
			);

		stop = installAgentUnfinishedSync({
			read,
			watch: (listener) => {
				notify = listener;
				return () => {};
			},
			directRows: () => [],
		});

		await Promise.resolve();
		await Promise.resolve();
		expect(read).toHaveBeenCalledTimes(1);

		// Unsupported backend does not retry on the timer alone.
		await vi.advanceTimersByTimeAsync(UNFINISHED_RETRY_MS * 2);
		expect(read).toHaveBeenCalledTimes(1);

		// When the feed later opens (after backend upgrade), sync retries.
		notify?.(LOCAL_BACKEND_PROFILE);
		await Promise.resolve();
		await Promise.resolve();
		expect(read).toHaveBeenCalledTimes(2);

		// Transport failure retries after UNFINISHED_RETRY_MS and succeeds.
		await vi.advanceTimersByTimeAsync(UNFINISHED_RETRY_MS);
		expect(read).toHaveBeenCalledTimes(3);
		expect(
			useAgentUnfinished.getState().items[
				unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-1")
			]?.agentId,
		).toBe("agent-1");
	});

	it("dismisses one episode without clearing a newer episode that arrived concurrently", async () => {
		const key = unfinishedKey(LOCAL_BACKEND_PROFILE, "agent-1");
		useAgentUnfinished
			.getState()
			.applyBatch(
				LOCAL_BACKEND_PROFILE,
				["agent-1"],
				new Map([
					["agent-1", unfinishedEntry("agent-1", { episode: "ep-old" })],
				]),
			);

		let resolveDismiss: ((value: boolean) => void) | undefined;
		const dismissFn = vi.fn(
			() =>
				new Promise<boolean>((resolve) => {
					resolveDismiss = resolve;
				}),
		);

		const pending = useAgentUnfinished
			.getState()
			.dismiss(LOCAL_BACKEND_PROFILE, "agent-1", "ep-old", dismissFn);
		expect(useAgentUnfinished.getState().dismissing[key]).toBe("ep-old");

		// A newer episode arrives while dismissal of ep-old is in flight.
		useAgentUnfinished
			.getState()
			.applyBatch(
				LOCAL_BACKEND_PROFILE,
				["agent-1"],
				new Map([
					["agent-1", unfinishedEntry("agent-1", { episode: "ep-new" })],
				]),
			);

		resolveDismiss?.(true);
		expect(await pending).toBe(true);
		expect(useAgentUnfinished.getState().items[key]?.episode).toBe("ep-new");
		expect(useAgentUnfinished.getState().dismissing[key]).toBeUndefined();
	});
});
