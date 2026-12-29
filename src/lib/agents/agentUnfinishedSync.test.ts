import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import {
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
			items: {},
			dismissing: {},
			dismissError: {},
		});
	});

	afterEach(() => {
		stop?.();
		stop = undefined;
		vi.useRealTimers();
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
