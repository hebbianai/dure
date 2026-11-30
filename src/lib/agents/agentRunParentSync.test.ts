import { describe, expect, it, vi } from "vitest";
import type { AgentRunParentV1 } from "@/lib/agents/agentRunParent";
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

function fixture(agents: Agent[]) {
	let current = agents;
	const listeners = new Set<() => void>();
	let backstop: (() => void) | undefined;
	const recorded: ReadonlyMap<string, AgentRunParentV1>[] = [];
	const read = vi.fn<AgentRunParentSyncDependencies["read"]>(
		async (_profileId, agentIds) =>
			new Map(agentIds.map((agentId) => [agentId, lead])),
	);
	const deps: AgentRunParentSyncDependencies = {
		readAgents: () => current,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		read,
		record: (reported) => {
			recorded.push(reported);
		},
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
		retry: () => backstop?.(),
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
		expect(f.read.mock.calls).toEqual([
			["local", ["worker-1", "worker-2"]],
			["remote-a", ["chat-worker"]],
		]);
		expect(f.recorded).toHaveLength(2);
		expect(f.recorded[0]?.get("worker-1")).toEqual(lead);

		// An Agent list change asks only about an Agent it has not answered.
		f.setAgents([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			managedAgentFixture({ id: "worker-3" }),
		]);
		await settle();
		f.retry();
		await settle();
		expect(f.read.mock.calls.slice(2)).toEqual([["local", ["worker-3"]]]);
		stop();
		expect(f.listening()).toBe(0);
	});

	it("asks again after a failed read, but never a backend that predates the read", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			chatAgent("chat-worker", "old-remote"),
		]);
		f.read
			.mockRejectedValueOnce(new Error("backend restarting"))
			.mockRejectedValueOnce(capabilityMissing());
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.recorded).toEqual([]);
		f.retry();
		await settle();
		f.retry();
		await settle();
		expect(f.read.mock.calls).toEqual([
			["local", ["worker-1"]],
			["old-remote", ["chat-worker"]],
			["local", ["worker-1"]],
		]);
		expect(f.recorded).toHaveLength(1);
		stop();
	});

	it("asks in batches the backend accepts", async () => {
		const agents = Array.from({ length: 130 }, (_, index) =>
			managedAgentFixture({ id: `worker-${index}` }),
		);
		const f = fixture(agents);
		const stop = installAgentRunParentSync(f.deps);
		await settle();
		expect(f.read.mock.calls.map(([, ids]) => ids.length)).toEqual([128, 2]);
		stop();
	});

	it("records nothing that arrives after it stopped", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		let answer: (value: ReadonlyMap<string, AgentRunParentV1>) => void = () =>
			undefined;
		f.read.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const stop = installAgentRunParentSync(f.deps);
		stop();
		answer(new Map([["worker-1", lead]]));
		await settle();
		expect(f.recorded).toEqual([]);
	});
});
