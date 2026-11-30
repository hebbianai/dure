import { describe, expect, it, vi } from "vitest";
import type { AgentCanonicalSpawnV1 } from "@/lib/agents/agentCanonicalSpawn";
import {
	AGENT_RUN_NAME_RETRY_MS,
	type AgentRunNameRuntimeDependencies,
	installAgentRunNameRuntime,
	listedRunNameSupplied,
} from "@/lib/agents/agentRunNameRuntime";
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
	const listeners = new Set<() => void>();
	const timers: Array<() => void> = [];
	const reads: string[] = [];
	const deps: AgentRunNameRuntimeDependencies = {
		readAgents: () => agents,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		readNameSupplied: (spawn) => {
			reads.push(spawn.operationId);
			return answer(spawn);
		},
		record: (agentId, spawn, supplied) => {
			agents = agents.map((candidate) =>
				candidate.id === agentId &&
				candidate.canonicalSpawn?.operationId === spawn.operationId
					? { ...candidate, nameSupplied: supplied }
					: candidate,
			);
			for (const listener of listeners) listener();
		},
		setTimeout: (listener, delayMs) => {
			expect(delayMs).toBe(AGENT_RUN_NAME_RETRY_MS);
			timers.push(listener);
			return timers.length as unknown as ReturnType<typeof setTimeout>;
		},
		clearTimeout: vi.fn(),
	};
	return {
		deps,
		reads,
		timers,
		agents: () => agents,
		set(next: Agent[]) {
			agents = next;
			for (const listener of listeners) listener();
		},
	};
}

describe("Run name facts", () => {
	it("reads the Run's fact from its catalog page, and nothing from an older backend", () => {
		const page = (entry: Record<string, unknown>) => ({
			schemaVersion: 1,
			runs: [entry],
			nextCursor: null,
		});
		expect(
			listedRunNameSupplied(
				page({ operationId: "spawn-1", agentNameSupplied: true }),
				"spawn-1",
			),
		).toBe(true);
		expect(
			listedRunNameSupplied(
				page({ operationId: "spawn-1", agentNameSupplied: false }),
				"spawn-1",
			),
		).toBe(false);
		expect(
			listedRunNameSupplied(page({ operationId: "spawn-1" }), "spawn-1"),
		).toBeUndefined();
		expect(
			listedRunNameSupplied(
				page({ operationId: "spawn-2", agentNameSupplied: true }),
				"spawn-1",
			),
		).toBeUndefined();
		expect(() => listedRunNameSupplied({}, "spawn-1")).toThrow();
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

	it("leaves a failing backend alone until the retry, and reads the others meanwhile", async () => {
		let reachable = false;
		const h = harness(
			[
				agent("remote-lead", { canonicalSpawn: run("spawn-remote", "team") }),
				agent("remote-worker", { canonicalSpawn: run("spawn-worker", "team") }),
				agent("local-lead", { canonicalSpawn: run("spawn-local") }),
			],
			async (spawn) => {
				if (spawn.backendProfileId === "team" && !reachable) {
					throw new Error("unreachable");
				}
				return true;
			},
		);
		const dispose = installAgentRunNameRuntime(h.deps);
		await settle();
		expect(h.reads).toEqual(["spawn-remote", "spawn-local"]);
		expect(h.timers).toHaveLength(1);

		reachable = true;
		h.timers[0]();
		await settle();
		expect(h.reads).toEqual([
			"spawn-remote",
			"spawn-local",
			"spawn-remote",
			"spawn-worker",
		]);
		expect(h.agents().every((entry) => entry.nameSupplied === true)).toBe(true);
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
