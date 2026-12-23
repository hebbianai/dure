import { describe, expect, it } from "vitest";
import type { AgentCanonicalSpawnV1 } from "@/lib/agents/agentCanonicalSpawn";
import {
	AGENT_RUN_NAME_MAX_RETRY_MS,
	AGENT_RUN_NAME_RETRY_MS,
	type AgentRunNameRuntimeDependencies,
	installAgentRunNameRuntime,
	listedRunName,
} from "@/lib/agents/agentRunNameRuntime";
import { resolveAgentPaneTitle } from "@/lib/workspace/pane/paneTitle";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

function run(
	operationId: string,
	backendProfileId = "local",
): AgentCanonicalSpawnV1 {
	return { schemaVersion: 1, backendProfileId, operationId };
}

function agent(id: string, fields: Partial<Agent> = {}): Agent {
	return managedAgentFixture({ id, name: id, ...fields });
}

async function settle(): Promise<void> {
	for (let index = 0; index < 20; index += 1) await Promise.resolve();
}

/** A store of Agents the runtime reads and records into, with the backend
 * answers it gets, and the timers it sets. */
function harness(
	initial: Agent[],
	answer: (spawn: AgentCanonicalSpawnV1) => Promise<boolean | undefined>,
) {
	let agents = initial;
	let clock = 0;
	const listeners = new Set<() => void>();
	const timers: Array<{
		listener: () => void;
		delayMs: number;
		cleared: boolean;
	}> = [];
	const reads: string[] = [];
	const deps: AgentRunNameRuntimeDependencies = {
		readAgents: () => agents,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		readName: async (spawn) => {
			reads.push(spawn.operationId);
			const supplied = await answer(spawn);
			return supplied === undefined ? undefined : { nameSupplied: supplied };
		},
		record: (agentId, spawn, name) => {
			agents = agents.map((candidate) =>
				candidate.id === agentId &&
				candidate.canonicalSpawn?.operationId === spawn.operationId
					? { ...candidate, ...name }
					: candidate,
			);
			for (const listener of listeners) listener();
		},
		now: () => clock,
		setTimeout: (listener, delayMs) => {
			timers.push({ listener, delayMs, cleared: false });
			return timers.length as unknown as ReturnType<typeof setTimeout>;
		},
		clearTimeout: (timer) => {
			timers[(timer as unknown as number) - 1].cleared = true;
		},
	};
	return {
		deps,
		reads,
		timers,
		agents: () => agents,
		/** The retry the runtime waits on now, if any. */
		pendingRetry: () => {
			const pending = timers.filter((timer) => !timer.cleared);
			return pending[pending.length - 1];
		},
		/** Let the pending retry's delay pass and fire it. */
		async elapse() {
			const open = timers.filter((timer) => !timer.cleared);
			const pending = open[open.length - 1];
			if (!pending) throw new Error("No retry is pending");
			pending.cleared = true;
			clock += pending.delayMs;
			pending.listener();
			await settle();
		},
		set(next: Agent[]) {
			agents = next;
			for (const listener of listeners) listener();
		},
	};
}

describe("Run name facts", () => {
	it("restores the original Run title when the next read no longer lists a deleted schedule", async () => {
		const original = agent("scheduled-aaaaaaaaaaaa", {
			canonicalSpawn: run("spawn-a"), nameSupplied: false,
		});
		const h = harness([{ ...original, scheduleName: "Morning triage" }], async () => false);
		const title = (agent: Agent) => resolveAgentPaneTitle({ agent });
		expect(title(h.agents()[0])).toBe("Morning triage");
		const dispose = installAgentRunNameRuntime({
			...h.deps,
			readName: async (spawn) => listedRunName({
				runs: [{ operationId: spawn.operationId, agentNameSupplied: false }],
			}, spawn.operationId),
		});
		await settle();
		expect(title(h.agents()[0])).toBe(title(original));
		expect(h.agents()[0].name).toBe(original.name);
		dispose();
	});

	it("backfills the schedule label by operation even after learning the slug was generated", async () => {
		const h = harness([agent("scheduled-aaaaaaaaaaaa", {
			canonicalSpawn: run("spawn-b", "remote"), nameSupplied: false,
		})], async () => false);
		const page = { runs: [
			{ operationId: "spawn-a", agentNameSupplied: false, scheduleName: "Other" },
			{ operationId: "spawn-b", agentNameSupplied: false, scheduleName: " Morning triage " },
		] };
		const dispose = installAgentRunNameRuntime({
			...h.deps,
			readName: async (spawn) => {
				expect(spawn.backendProfileId).toBe("remote");
				return listedRunName(page, spawn.operationId);
			},
		});
		await settle();
		expect(h.agents()[0].scheduleName).toBe("Morning triage");
		dispose();
	});

	it("reads the Run's fact from its catalog page, and nothing from an older backend", () => {
		const page = (entry: Record<string, unknown>) => ({
			schemaVersion: 1,
			runs: [entry],
			nextCursor: null,
		});
		expect(
			listedRunName(
				page({ operationId: "spawn-1", agentNameSupplied: true }),
				"spawn-1",
			),
		).toEqual({ nameSupplied: true });
		expect(
			listedRunName(
				page({ operationId: "spawn-1", agentNameSupplied: false }),
				"spawn-1",
			),
		).toEqual({ nameSupplied: false });
		expect(
			listedRunName(page({ operationId: "spawn-1" }), "spawn-1"),
		).toBeUndefined();
		expect(
			listedRunName(
				page({ operationId: "spawn-2", agentNameSupplied: true }),
				"spawn-1",
			),
		).toBeUndefined();
		expect(() => listedRunName({}, "spawn-1")).toThrow();
	});

	it("keeps each Run's fact on its Agent, existing Agents included, one read each", async () => {
		const h = harness(
			[
				agent("lead-auth", { canonicalSpawn: run("spawn-lead") }),
				agent("claude-f02f7327753c", { canonicalSpawn: run("spawn-made-up") }),
				// Read already, and no Run: nothing to ask.
				agent("lead-billing", {
					canonicalSpawn: run("spawn-billing"),
					nameSupplied: true,
				}),
				agent("imported"),
			],
			async (spawn) => spawn.operationId === "spawn-lead",
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		expect(h.reads).toEqual(["spawn-lead", "spawn-made-up"]);
		expect(h.agents().map((entry) => entry.nameSupplied)).toEqual([
			true,
			false,
			true,
			undefined,
		]);

		// A Run presented later is read as it arrives.
		h.set([
			...h.agents(),
			agent("lead-search", { canonicalSpawn: run("spawn-search") }),
		]);
		await settle();
		expect(h.reads).toEqual(["spawn-lead", "spawn-made-up", "spawn-search"]);
		expect(h.agents()[h.agents().length - 1].nameSupplied).toBe(false);
		dispose();
	});

	it("asks a backend that does not say once, and leaves the Agent as it was", async () => {
		const h = harness(
			[agent("lead-auth", { canonicalSpawn: run("spawn-lead") })],
			async () => undefined,
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		h.set([...h.agents()]);
		await settle();
		expect(h.reads).toEqual(["spawn-lead"]);
		expect("nameSupplied" in h.agents()[0]).toBe(false);
		dispose();
	});

	it("reads past an Agent whose read fails, and retries it on its own backoff", async () => {
		let reachable = false;
		const h = harness(
			[
				agent("remote-lead", { canonicalSpawn: run("spawn-remote", "team") }),
				agent("remote-worker", {
					canonicalSpawn: run("spawn-worker", "team"),
				}),
				agent("local-lead", { canonicalSpawn: run("spawn-local") }),
			],
			async (spawn) => {
				if (spawn.operationId === "spawn-remote" && !reachable) {
					throw new Error("unreachable");
				}
				return true;
			},
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		// The failing Agent blocks no other, on its backend or another.
		expect(h.reads).toEqual(["spawn-remote", "spawn-worker", "spawn-local"]);
		expect(h.agents().map((entry) => entry.nameSupplied)).toEqual([
			undefined,
			true,
			true,
		]);

		// Each failure in a row doubles its wait, up to the cap.
		const waits: number[] = [];
		for (let failure = 0; failure < 7; failure += 1) {
			waits.push(h.pendingRetry()?.delayMs ?? -1);
			await h.elapse();
		}
		expect(waits).toEqual([
			AGENT_RUN_NAME_RETRY_MS,
			2 * AGENT_RUN_NAME_RETRY_MS,
			4 * AGENT_RUN_NAME_RETRY_MS,
			8 * AGENT_RUN_NAME_RETRY_MS,
			16 * AGENT_RUN_NAME_RETRY_MS,
			AGENT_RUN_NAME_MAX_RETRY_MS,
			AGENT_RUN_NAME_MAX_RETRY_MS,
		]);

		reachable = true;
		await h.elapse();
		expect(h.agents()[0].nameSupplied).toBe(true);
		expect(h.pendingRetry()).toBeUndefined();
		dispose();
	});

	it("stops retrying an Agent that no longer waits for its fact", async () => {
		const h = harness(
			[agent("remote-lead", { canonicalSpawn: run("spawn-remote", "team") })],
			async () => {
				throw new Error("unreachable");
			},
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		expect(h.pendingRetry()).toBeDefined();
		h.set([]);
		await settle();
		expect(h.pendingRetry()).toBeUndefined();
		dispose();
	});

	it("records nothing once disposed", async () => {
		let answer: (value: boolean) => void = () => {};
		const h = harness(
			[agent("lead-auth", { canonicalSpawn: run("spawn-lead") })],
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		dispose();
		answer(true);
		await settle();
		expect("nameSupplied" in h.agents()[0]).toBe(false);
	});
});
