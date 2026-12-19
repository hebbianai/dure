import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import { describe, expect, it, vi } from "vitest";
import type { AgentReadMarks } from "@/lib/agents/agentReadMarks";
import { withReadMarks } from "@/lib/agents/agentReadMarks";
import {
	type AgentReadMarkSyncDependencies,
	installAgentReadMarkSync,
} from "@/lib/agents/agentReadMarkSync";
import { dureBackendInvokeFailure } from "@/lib/ipc/dureBackend";
import type { AgentReadMarkV1 } from "@/lib/ipc/dureAgentRead";
import type { Agent } from "@/types";

/** An Agent whose runtime the backend `profileId` hosts. */
function agent(id: string, profileId = "local"): Agent {
	return {
		id,
		interactionProfile: {
			kind: "structured_protocol",
			backendProfileId: profileId,
			interactionSessionId: `session-${id}`,
		},
	} as unknown as Agent;
}

/** A failure as the backend transport words it. */
const failure = (code: string, details: Record<string, unknown>) =>
	dureBackendInvokeFailure({ code, message: code, details }, "failed", "failed");
const missing = failure("backend_transport_capability_missing", {
	capability: "agent_read.v1",
});

/** One window's store and the backends it talks to, by profile. */
function harness(
	agents: Agent[],
	backends: Record<string, Map<string, Record<string, number>>>,
) {
	let local: Record<string, AgentReadMarks> = {};
	const known = new Set<string>();
	const markListeners = new Set<() => void>();
	let changed: AgentChangeListener = () => {};
	const reads: [string, readonly string[]][] = [];
	const writes: [string, AgentReadMarkV1][] = [];
	let failWrites: unknown;
	let finished: number | undefined;
	const setLocal = (next: Record<string, AgentReadMarks>) => {
		local = next;
		for (const listener of markListeners) listener();
	};
	const deps: AgentReadMarkSyncDependencies = {
		readAgents: () => agents,
		subscribeAgents: () => () => {},
		readMarks: () => local,
		subscribeMarks: (listener) => {
			markListeners.add(listener);
			return () => markListeners.delete(listener);
		},
		publish: (reported) => {
			const next = { ...local };
			for (const [agentId, marks] of reported) {
				known.add(agentId);
				const merged = withReadMarks(next[agentId], marks);
				if (merged) next[agentId] = merged;
			}
			setLocal(next);
		},
		forget: (agentIds) => {
			for (const agentId of agentIds) known.delete(agentId);
		},
		read: async (profileId, agentIds) => {
			reads.push([profileId, agentIds]);
			const backend = backends[profileId];
			if (!backend) throw missing;
			return new Map(agentIds.map((id) => [id, { ...backend.get(id) }]));
		},
		write: async (profileId, mark) => {
			writes.push([profileId, mark]);
			if (failWrites) throw failWrites;
			const backend = backends[profileId];
			if (!backend) throw missing;
			const marks = backend.get(mark.agentId) ?? {};
			// The backend holds a mark to the turns the Agent finished.
			const asked = Math.min(mark.readThrough, finished ?? mark.readThrough);
			const readThrough = Math.max(marks[mark.terminalEpoch] ?? 0, asked);
			backend.set(mark.agentId, { ...marks, [mark.terminalEpoch]: readThrough });
			return { ...mark, readThrough };
		},
		watch: (listener) => {
			changed = listener;
			return () => {};
		},
		setInterval: () => 0 as unknown as ReturnType<typeof setInterval>,
		clearInterval: () => {},
	};
	return {
		deps,
		reads,
		writes,
		known,
		local: () => local,
		/** This window's person looked at an agent. */
		ack: (agentId: string, terminalEpoch: string, readThrough: number) =>
			setLocal({
				...local,
				[agentId]: withReadMarks(local[agentId], { [terminalEpoch]: readThrough }) ?? {},
			}),
		announce: (profileId: string, agentIds?: readonly string[]) =>
			changed(profileId, agentIds),
		failWrites: (error: unknown) => {
			failWrites = error;
		},
		/** The turns every Agent has finished, as the backend counts them. */
		finish: (turns: number | undefined) => {
			finished = turns;
		},
	};
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("installAgentReadMarkSync", () => {
	it("reads each backend's marks of its own agents once", async () => {
		const local = new Map([["agent-a", { "terminal-1": 2 }]]);
		const remote = new Map([["agent-r", { "terminal-9": 1 }]]);
		const window = harness([agent("agent-a"), agent("agent-b"), agent("agent-r", "remote")], {
			local,
			remote,
		});
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		expect(window.reads).toEqual([
			["local", ["agent-a", "agent-b"]],
			["remote", ["agent-r"]],
		]);
		expect(window.local()).toEqual({
			"agent-a": { "terminal-1": 2 },
			"agent-r": { "terminal-9": 1 },
		});
		expect([...window.known].sort()).toEqual(["agent-a", "agent-b", "agent-r"]);
		// Nothing this window read past them: nothing is written.
		expect(window.writes).toEqual([]);
		stop();
	});

	it("tells the backend what the person read here, once, and only further", async () => {
		const backend = new Map([["agent-a", { "terminal-1": 2 }]]);
		const window = harness([agent("agent-a")], { local: backend });
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		window.ack("agent-a", "terminal-1", 2);
		await settle();
		expect(window.writes).toEqual([]);
		window.ack("agent-a", "terminal-1", 4);
		window.ack("agent-a", "terminal-1", 4);
		await settle();
		expect(window.writes).toEqual([
			["local", { agentId: "agent-a", terminalEpoch: "terminal-1", readThrough: 4 }],
		]);
		expect(backend.get("agent-a")).toEqual({ "terminal-1": 4 });
		// A new Host's starting result, read here, is told too.
		window.ack("agent-a", "terminal-2", 0);
		await settle();
		expect(backend.get("agent-a")).toEqual({ "terminal-1": 4, "terminal-2": 0 });
		stop();
	});

	it("reads again what another client raised, and every agent after a gap", async () => {
		const backend = new Map([["agent-a", { "terminal-1": 1 }]]);
		const window = harness([agent("agent-a"), agent("agent-b")], { local: backend });
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		backend.set("agent-a", { "terminal-1": 6 });
		window.announce("local", ["agent-a"]);
		await settle();
		expect(window.reads[window.reads.length - 1]).toEqual(["local", ["agent-a"]]);
		expect(window.local()["agent-a"]).toEqual({ "terminal-1": 6 });
		window.announce("local");
		await settle();
		expect(window.reads[window.reads.length - 1]).toEqual([
			"local",
			["agent-a", "agent-b"],
		]);
		// What another client raised is not written back.
		expect(window.writes).toEqual([]);
		stop();
	});

	it("asks a backend that predates read marks nothing more", async () => {
		const window = harness([agent("agent-old", "older")], {});
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		window.ack("agent-old", "terminal-1", 3);
		await settle();
		expect(window.reads).toEqual([["older", ["agent-old"]]]);
		expect(window.writes).toEqual([]);
		expect(window.known.size).toBe(0);
		stop();
	});

	it("leaves an agent its backend refused, and writes again after a failure", async () => {
		const backend = new Map<string, Record<string, number>>();
		const window = harness([agent("agent-a")], { local: backend });
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		window.failWrites(new Error("offline"));
		window.ack("agent-a", "terminal-1", 1);
		await settle();
		expect(window.writes).toHaveLength(1);
		window.failWrites(undefined);
		window.ack("agent-a", "terminal-1", 2);
		await settle();
		expect(backend.get("agent-a")).toEqual({ "terminal-1": 2 });

		window.failWrites(
			failure("agent_read_agent_not_found", { disposition: "terminal" }),
		);
		window.ack("agent-a", "terminal-1", 3);
		await settle();
		const asked = window.writes.length;
		window.ack("agent-a", "terminal-1", 4);
		await settle();
		expect(window.writes).toHaveLength(asked);
		stop();
	});
});

describe("installAgentReadMarkSync against a backend that bounds marks", () => {
	it("takes a mark the backend held lower as written", async () => {
		const backend = new Map<string, Record<string, number>>();
		const window = harness([agent("agent-a")], { local: backend });
		const stop = installAgentReadMarkSync(window.deps);
		await settle();
		// This window counted further than the Agent has finished.
		window.finish(2);
		window.ack("agent-a", "terminal-1", 5);
		await settle();
		expect(backend.get("agent-a")).toEqual({ "terminal-1": 2 });
		const asked = window.writes.length;
		window.announce("local", ["agent-a"]);
		await settle();
		expect(window.writes).toHaveLength(asked);
		// A later turn read is written again.
		window.finish(6);
		window.ack("agent-a", "terminal-1", 6);
		await settle();
		expect(backend.get("agent-a")).toEqual({ "terminal-1": 6 });
		stop();
	});
});

describe("installAgentReadMarkSync's own runtime", () => {
	it("stops following the backends when it is removed", async () => {
		const window = harness([agent("agent-a")], { local: new Map() });
		const stopWatching = vi.fn();
		const stop = installAgentReadMarkSync({ ...window.deps, watch: () => stopWatching });
		stop();
		expect(stopWatching).toHaveBeenCalledOnce();
		window.ack("agent-a", "terminal-1", 1);
		await settle();
		expect(window.writes).toEqual([]);
	});
});
