import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import {
	AGENT_UPDATE_RETRY_MS,
	type AgentUpdateDependencies,
	getAgentUpdateRun,
	isAgentUpdateRunning,
	resetAgentUpdateRunForTest,
	startAgentAgain,
	startAgentUpdate,
} from "@/lib/agents/agentUpdateRun";

const READY: AgentUpdateRowState = { kind: "ready", scheduled: false };
const WORKING: AgentUpdateRowState = {
	kind: "waiting",
	reason: "agent_working",
	message: "",
};

const candidate = (agentId: string) => ({
	agentId,
	name: agentId,
	fromVersion: "0.2.142",
});

/** Backend answers per agent, in order; the last one repeats. */
function fakeBackend(answers: Record<string, AgentUpdateRowState[]>) {
	const hosts: Record<string, { revision?: string; resting: AgentUpdateRowState }> = {};
	let wakeHosts: (() => void) | undefined;
	let now = 1_000;
	let inFlight = 0;
	const calls: string[] = [];
	const deps: AgentUpdateDependencies = {
		update: vi.fn(async (agentId: string) => {
			inFlight += 1;
			expect(inFlight).toBe(1);
			calls.push(agentId);
			await Promise.resolve();
			inFlight -= 1;
			const queue = answers[agentId] ?? [];
			return queue.length > 1 ? queue.shift()! : (queue[0] ?? { kind: "updated" });
		}),
		startAgain: vi.fn(async () => ({ kind: "updated" }) as const),
		host: (agentId) => hosts[agentId] ?? { revision: "1", resting: READY },
		focused: () => new Set(["focused"]),
		watchHosts: (wake) => {
			wakeHosts = wake;
			return () => {
				wakeHosts = undefined;
			};
		},
		now: () => now,
	};
	return {
		deps,
		calls,
		hosts,
		advance: (ms: number) => {
			now += ms;
		},
		hostReport: () => wakeHosts?.(),
		watching: () => wakeHosts !== undefined,
	};
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const states = () =>
	Object.fromEntries(
		getAgentUpdateRun().rows.map((row) => [row.agentId, row.state.kind]),
	);

afterEach(resetAgentUpdateRunForTest);

describe("the Update agents run", () => {
	it("takes one agent at a time, the focused one last", async () => {
		const backend = fakeBackend({});
		startAgentUpdate(
			["focused", "a", "b"].map(candidate),
			backend.deps,
		);
		await settled();

		expect(backend.calls).toEqual(["a", "b", "focused"]);
		expect(states()).toEqual({
			focused: "updated",
			a: "updated",
			b: "updated",
		});
		expect(isAgentUpdateRunning()).toBe(false);
	});

	it("asks a held-back agent again once its Host reads as resting, or after a minute", async () => {
		const backend = fakeBackend({ a: [WORKING, WORKING, { kind: "updated" }] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "waiting", b: "updated" });
		expect(backend.watching()).toBe(true);

		// A report that still reads as working asks nothing.
		backend.hosts.a = { revision: "2", resting: WORKING };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b"]);

		// Resting: asked again, and refused again.
		backend.hosts.a = { revision: "3", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a"]);

		// Nothing new from the Host: not again before a minute has passed.
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a"]);
		backend.advance(AGENT_UPDATE_RETRY_MS);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "b", "a", "a"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
		expect(backend.watching()).toBe(false);
	});

	it("asks an agent held at its usage limit again only after its Host moves on", async () => {
		const LIMIT: AgentUpdateRowState = {
			kind: "waiting",
			reason: "agent_provider_limit",
			message: "",
		};
		const backend = fakeBackend({ a: [LIMIT, { kind: "updated" }] });
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		expect(states()).toEqual({ a: "waiting" });

		// The limit resets, but the Host still holds the turn that hit it.
		backend.advance(AGENT_UPDATE_RETRY_MS * 5);
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a"]);

		// Its next turn ended.
		backend.hosts.a = { revision: "2", resting: READY };
		backend.hostReport();
		await settled();
		expect(backend.calls).toEqual(["a", "a"]);
		expect(states()).toEqual({ a: "updated" });
	});

	it("stops at an agent that stopped and didn't start, until it starts again", async () => {
		const backend = fakeBackend({
			a: [{ kind: "start_failed", message: "refused" }],
		});
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		expect(backend.calls).toEqual(["a"]);
		expect(getAgentUpdateRun().stoppedAt).toBe("a");
		expect(states()).toEqual({ a: "start_failed", b: "ready" });
		expect(isAgentUpdateRunning()).toBe(true);

		await startAgentAgain("a");
		await settled();
		expect(backend.deps.startAgain).toHaveBeenCalledWith("a");
		expect(getAgentUpdateRun().stoppedAt).toBeNull();
		expect(backend.calls).toEqual(["a", "b"]);
		expect(states()).toEqual({ a: "updated", b: "updated" });
	});

	it("shows a refusal that throws and goes on with the rest", async () => {
		const backend = fakeBackend({});
		vi.mocked(backend.deps.update).mockRejectedValueOnce(
			new Error("backend_unreachable"),
		);
		startAgentUpdate([candidate("a"), candidate("b")], backend.deps);
		await settled();

		expect(getAgentUpdateRun().rows[0]?.state).toEqual({
			kind: "refused",
			message: "backend_unreachable",
		});
		expect(states()).toEqual({ a: "refused", b: "updated" });
	});

	it("keeps a going run's agents when asked to start another", async () => {
		const backend = fakeBackend({ a: [WORKING] });
		backend.hosts.a = { revision: "1", resting: WORKING };
		startAgentUpdate([candidate("a")], backend.deps);
		await settled();
		startAgentUpdate([candidate("b")], backend.deps);
		await settled();

		expect(getAgentUpdateRun().rows.map((row) => row.agentId)).toEqual(["a"]);
	});
});
