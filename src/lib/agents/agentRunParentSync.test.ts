import { describe, expect, it, vi } from "vitest";
import {
	type AgentRunParentV1,
	withReportedAgentRunParents,
} from "@/lib/agents/agentRunParent";
import {
	type AgentRunParentSyncDependencies,
	installAgentRunParentSync,
} from "@/lib/agents/agentRunParentSync";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

function chatAgent(id: string, backendProfileId: string): Agent {
	return {
		...managedAgentFixture({ id }),
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
		},
	} as Agent;
}

function capabilityMissing(): DureBackendRequestError {
	return new DureBackendRequestError(
		"backend_transport_capability_missing",
		"missing",
		{ kind: "transport" },
		{ capability: "agent_spawn.parents.v1" },
	);
}

const lead = { sessionId: "s-old", workspaceId: "ws", leadAgentId: "lead" };
const MINUTE = 60_000;

function fixture(agents: Agent[]) {
	let current = agents;
	let now = 0;
	const listeners = new Set<() => void>();
	let backstop: (() => void) | undefined;
	const recorded: ReadonlyMap<string, AgentRunParentV1>[] = [];
	const read = vi.fn<AgentRunParentSyncDependencies["read"]>(
		async (_profileId, agentIds) => ({
			parents: new Map(agentIds.map((agentId) => [agentId, lead])),
			unread: new Set<string>(),
		}),
	);
	const deps: AgentRunParentSyncDependencies = {
		readAgents: () => current,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		read,
		// As the store does: the answer lands in the Agent list, which
		// notifies its listeners.
		record: (reported) => {
			recorded.push(reported);
			const next = withReportedAgentRunParents(current, reported);
			if (next === current) return;
			current = [...next];
			for (const listener of listeners) listener();
		},
		now: () => now,
		setInterval: (listener) => {
			backstop = listener;
			return 0 as unknown as ReturnType<typeof setInterval>;
		},
		clearInterval: () => {
			backstop = undefined;
		},
	};
	return {
		deps,
		read,
		recorded,
		setAgents(next: Agent[]) {
			current = next;
			for (const listener of listeners) listener();
		},
		/** The backstop tick, `elapsed` after the previous one. */
		tick: async (elapsed = MINUTE) => {
			now += elapsed;
			backstop?.();
			await settle();
		},
		asked: () => read.mock.calls.map(([profile, ids]) => [profile, [...ids]]),
		parentOf: (id: string) =>
			current.find((agent) => agent.id === id)?.runParent,
		listening: () => listeners.size,
	};
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("installAgentRunParentSync", () => {
	it("asks each backend once about the Agents it runs and records the answer", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			chatAgent("chat-worker", "remote-a"),
			{ ...managedAgentFixture({ id: "unbound" }), runtimeBinding: undefined },
		]);
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["remote-a", ["chat-worker"]],
		]);
		expect(f.recorded).toHaveLength(2);
		expect(f.recorded[0]?.get("worker-1")).toEqual(lead);

		// A list change asks only about an Agent it has not answered.
		f.setAgents([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			managedAgentFixture({ id: "worker-3" }),
		]);
		await settle();
		await f.tick();
		expect(f.asked().slice(2)).toEqual([["local", ["worker-3"]]]);
		stop();
		expect(f.listening()).toBe(0);
	});

	it("retries a failed read on the backstop only, with backoff", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		f.read
			.mockRejectedValueOnce(new Error("backend restarting"))
			.mockRejectedValueOnce(new Error("still restarting"));
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		// A list change does not ask a failing Agent again.
		f.setAgents([managedAgentFixture({ id: "worker-1", name: "renamed" })]);
		await settle();
		expect(f.read).toHaveBeenCalledTimes(1);
		await f.tick(); // one minute: the first retry is due
		expect(f.read).toHaveBeenCalledTimes(2);
		await f.tick(); // the second retry waits two minutes
		expect(f.read).toHaveBeenCalledTimes(2);
		await f.tick();
		expect(f.read).toHaveBeenCalledTimes(3);
		expect(f.recorded).toHaveLength(1);
		await f.tick(16 * MINUTE);
		expect(f.read).toHaveBeenCalledTimes(3);
		stop();
	});

	it("never asks a backend that predates the read again", async () => {
		const f = fixture([chatAgent("chat-worker", "old-remote")]);
		f.read.mockRejectedValueOnce(capabilityMissing());
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		await f.tick(20 * MINUTE);
		f.setAgents([
			chatAgent("chat-worker", "old-remote"),
			chatAgent("other", "old-remote"),
		]);
		await settle();
		expect(f.read).toHaveBeenCalledTimes(1);
		stop();
	});

	it("asks every batch even when one fails, and retries only what failed", async () => {
		const agents = Array.from({ length: 130 }, (_, index) =>
			managedAgentFixture({ id: `worker-${index}` }),
		);
		const f = fixture(agents);
		f.read.mockRejectedValueOnce(new Error("busy"));
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2]);
		expect(f.recorded).toHaveLength(1);
		await f.tick();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2, 128]);
		stop();
	});

	it("retries an Agent whose Run record the backend could not read", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
		]);
		f.read.mockResolvedValueOnce({
			parents: new Map([["worker-1", lead]]),
			unread: new Set(["worker-2"]),
		});
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.recorded[0]?.get("worker-1")).toEqual(lead);
		await f.tick();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["local", ["worker-2"]],
		]);
		stop();
	});

	it("records an answer again when a later write of the Agent list drops it", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.parentOf("worker-1")).toEqual(lead);
		// A rehydration from storage written before the answer.
		f.setAgents([managedAgentFixture({ id: "worker-1" })]);
		await settle();
		expect(f.parentOf("worker-1")).toEqual(lead);
		expect(f.read).toHaveBeenCalledTimes(1);
		// An Agent the list still records needs nothing.
		const recorded = f.recorded.length;
		f.setAgents([...f.deps.readAgents()]);
		await settle();
		expect(f.recorded).toHaveLength(recorded);
		stop();
	});

	it("records nothing that arrives after it stopped", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		let answer: (
			value: Awaited<ReturnType<AgentRunParentSyncDependencies["read"]>>,
		) => void = () => undefined;
		f.read.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const stop = installAgentRunParentSync(f.deps);
		stop();
		answer({ parents: new Map([["worker-1", lead]]), unread: new Set() });
		await settle();
		expect(f.recorded).toEqual([]);
	});
});
