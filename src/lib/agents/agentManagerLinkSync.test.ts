import { describe, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import {
	type AgentManagerLinkSyncDependencies,
	holdAgentManagerChoices,
	installAgentManagerLinkSync,
} from "@/lib/agents/agentManagerLinkSync";
import {
	type AgentManagerLinkV1,
	withoutAgentManagerChoices,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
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

function refusal(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_manager_manager_other_project",
		"refused",
		{ kind: "operation", disposition: "terminal" },
	);
}

const lead = { sessionId: "s-old", workspaceId: "ws", leadAgentId: "lead" };
const MINUTE = 60_000;

function fixture(agents: Agent[]) {
	let current = agents;
	let now = 0;
	const listeners = new Set<() => void>();
	let backstop: (() => void) | undefined;
	let announce: AgentChangeListener = () => undefined;
	const recorded: ReadonlyMap<string, AgentManagerLinkV1>[] = [];
	const read = vi.fn<AgentManagerLinkSyncDependencies["read"]>(
		async (_profileId, agentIds) => ({
			links: new Map(agentIds.map((agentId) => [agentId, { runParent: lead }])),
			unread: new Set<string>(),
			choices: true,
		}),
	);
	const choose = vi.fn<AgentManagerLinkSyncDependencies["choose"]>(
		async () => undefined,
	);
	const readRecordedRuns = vi.fn<
		AgentManagerLinkSyncDependencies["readRecordedRuns"]
	>(async () => []);
	const write = (next: readonly Agent[]) => {
		if (next === current) return;
		current = [...next];
		for (const listener of listeners) listener();
	};
	const deps: AgentManagerLinkSyncDependencies = {
		readAgents: () => current,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		read,
		readRecordedRuns,
		// As the store does: the answer lands in the Agent list, which
		// notifies its listeners.
		record: (reported) => {
			recorded.push(reported);
			write(withReportedAgentManagerLinks(current, reported));
		},
		choose,
		forget: (agentIds) => write(withoutAgentManagerChoices(current, agentIds)),
		watch: (listener) => {
			announce = listener;
			return () => {
				announce = () => undefined;
			};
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
		readRecordedRuns,
		choose,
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
		/** The backend's manager change feed. */
		announce: async (profileId: string, agentIds?: readonly string[]) => {
			announce(profileId, agentIds);
			await settle();
		},
		asked: () => read.mock.calls.map(([profile, ids]) => [profile, [...ids]]),
		agent: (id: string) => current.find((agent) => agent.id === id),
		listening: () => listeners.size,
	};
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const nothingRecorded = () => ({
	links: new Map<string, AgentManagerLinkV1>(),
	unread: new Set<string>(),
	choices: true,
});

describe("a Run an agent of this computer started on a remote backend", () => {
	it("sits under that agent by this computer's record, never another profile's", async () => {
		const f = fixture([
			managedAgentFixture({ id: "lead-here" }),
			chatAgent("worker-there", "build-box"),
			chatAgent("worker-elsewhere", "gpu-box"),
		]);
		f.read.mockImplementation(async () => nothingRecorded());
		f.readRecordedRuns.mockImplementation(async (agentIds) =>
			agentIds.flatMap((childAgentId) => [
				{ profileId: "build-box", childAgentId, parentAgentId: "lead-here" },
			]),
		);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-there")?.runParent).toEqual({
			agentId: "lead-here",
		});
		// Recorded over build-box: not this Agent's, which runs on gpu-box.
		expect(f.agent("worker-elsewhere")?.runParent).toBeUndefined();
		// This computer's own Agents are never looked up there.
		expect(f.readRecordedRuns.mock.calls.map(([ids]) => [...ids])).toEqual([
			["worker-there"],
			["worker-elsewhere"],
		]);
		stop();
	});

	it("keeps its parent while that backend can't be reached", async () => {
		const f = fixture([chatAgent("worker-there", "build-box")]);
		f.read.mockRejectedValue(
			new DureBackendRequestError("backend_transport_unreachable", "down", {
				kind: "transport",
			}),
		);
		f.readRecordedRuns.mockResolvedValue([
			{
				profileId: "build-box",
				childAgentId: "worker-there",
				parentAgentId: "lead-here",
			},
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-there")?.runParent).toEqual({
			agentId: "lead-here",
		});
		stop();
	});

	it("stands over a parent the remote reports, also once the list loses it", async () => {
		const f = fixture([chatAgent("worker-there", "build-box")]);
		f.read.mockImplementation(async () => ({
			links: new Map([
				["worker-there", { runParent: { agentId: "someone-else" } }],
			]),
			unread: new Set<string>(),
			choices: true,
		}));
		f.readRecordedRuns.mockResolvedValue([
			{
				profileId: "build-box",
				childAgentId: "worker-there",
				parentAgentId: "lead-here",
			},
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-there")?.runParent).toEqual({
			agentId: "lead-here",
		});
		// A list rehydrated without it gets this computer's parent back.
		f.setAgents([chatAgent("worker-there", "build-box")]);
		await settle();
		expect(f.agent("worker-there")?.runParent).toEqual({
			agentId: "lead-here",
		});
		stop();
	});

	it("asks again when this computer's record couldn't be read for now", async () => {
		const f = fixture([chatAgent("worker-there", "build-box")]);
		f.read.mockImplementation(async () => nothingRecorded());
		f.readRecordedRuns
			.mockRejectedValueOnce(
				new DureBackendRequestError("backend_transport_queue_timeout", "busy", {
					kind: "transport",
				}),
			)
			.mockResolvedValue([
				{
					profileId: "build-box",
					childAgentId: "worker-there",
					parentAgentId: "lead-here",
				},
			]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-there")?.runParent).toBeUndefined();
		await f.tick();
		expect(f.agent("worker-there")?.runParent).toEqual({
			agentId: "lead-here",
		});
		expect(f.readRecordedRuns).toHaveBeenCalledTimes(2);
		stop();
	});

	it("isn't read again from a backend of this computer that keeps no such record", async () => {
		const f = fixture([chatAgent("worker-there", "build-box")]);
		f.read.mockImplementation(async () => nothingRecorded());
		f.readRecordedRuns.mockRejectedValue(
			new DureBackendRequestError(
				"backend_transport_capability_missing",
				"missing",
				{ kind: "transport" },
				{ capability: "client_link.v1" },
			),
		);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		await f.announce("build-box", ["worker-there"]);
		expect(f.readRecordedRuns).toHaveBeenCalledTimes(1);
		expect(f.asked()).toHaveLength(2);
		stop();
	});
});

describe("installAgentManagerLinkSync", () => {
	it("asks each backend once about the Agents it runs and records the answer", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			chatAgent("chat-worker", "remote-a"),
			{ ...managedAgentFixture({ id: "unbound" }), runtimeBinding: undefined },
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["remote-a", ["chat-worker"]],
		]);
		expect(f.recorded).toHaveLength(2);
		expect(f.recorded[0]?.get("worker-1")).toEqual({ runParent: lead });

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

	it("records the choice the backend holds over the copy this client kept", async () => {
		const f = fixture([
			{
				...managedAgentFixture({ id: "worker-1" }),
				managerChoice: { topLevel: true },
			},
		]);
		f.read.mockResolvedValueOnce({
			links: new Map([
				["worker-1", { runParent: lead, managerChoice: { agentId: "lead" } }],
			]),
			unread: new Set(),
			choices: true,
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")).toMatchObject({
			runParent: lead,
			managerChoice: { agentId: "lead" },
		});
		expect(f.choose).not.toHaveBeenCalled();
		stop();
	});

	it("asks again about the Agents a backend announces a new choice for", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			chatAgent("chat-worker", "remote-a"),
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		f.read.mockResolvedValueOnce({
			links: new Map([
				["worker-2", { managerChoice: { agentId: "worker-1" } }],
			]),
			unread: new Set(),
			choices: true,
		});
		await f.announce("local", ["worker-2"]);
		expect(f.asked().slice(2)).toEqual([["local", ["worker-2"]]]);
		expect(f.agent("worker-2")?.managerChoice).toEqual({ agentId: "worker-1" });

		// A resync asks again about every Agent that backend runs.
		await f.announce("local");
		expect(f.asked().slice(3)).toEqual([["local", ["worker-1", "worker-2"]]]);
		stop();
		await f.announce("local");
		expect(f.read).toHaveBeenCalledTimes(4);
	});

	it("keeps a held move over a read already on its way, and the backend's answer again once refused", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		f.read.mockImplementation(async (_profile, agentIds) => ({
			links: new Map(
				agentIds.map((agentId) => [
					agentId,
					{ managerChoice: { agentId: "lead" } },
				]),
			),
			unread: new Set(),
			choices: true,
		}));
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")?.managerChoice).toEqual({ agentId: "lead" });

		const release = holdAgentManagerChoices("local", ["worker-1"], {
			topLevel: true,
		});
		f.setAgents(
			f.deps
				.readAgents()
				.map((agent) => ({ ...agent, managerChoice: { topLevel: true } })),
		);
		await f.announce("local", ["worker-1"]);
		expect(f.agent("worker-1")?.managerChoice).toEqual({ topLevel: true });
		expect(f.choose).not.toHaveBeenCalled();

		release(new Map([["worker-1", { agentId: "lead" }]]));
		await f.announce("local", ["worker-1"]);
		expect(f.agent("worker-1")?.managerChoice).toEqual({ agentId: "lead" });
		stop();
		// A stopped sync holds nothing.
		holdAgentManagerChoices("local", ["worker-1"], { topLevel: true })();
	});

	it("hands a choice this client kept to a backend that has none, once, and drops one it refuses", async () => {
		const f = fixture([
			{
				...managedAgentFixture({ id: "worker-1" }),
				managerChoice: { agentId: "lead" },
			},
			{
				...managedAgentFixture({ id: "worker-2" }),
				managerChoice: { agentId: "lead" },
			},
			{
				...managedAgentFixture({ id: "worker-3" }),
				managerChoice: { topLevel: true },
			},
			managedAgentFixture({ id: "worker-4" }),
		]);
		f.choose.mockImplementation(async (_profile, _ids, choice) => {
			if ("topLevel" in choice) throw refusal();
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.choose.mock.calls).toEqual([
			["local", ["worker-1", "worker-2"], { agentId: "lead" }],
			["local", ["worker-3"], { topLevel: true }],
		]);
		expect(f.agent("worker-1")?.managerChoice).toEqual({ agentId: "lead" });
		expect(f.agent("worker-3")?.managerChoice).toBeUndefined();

		// Read again, the backend still has none of them: nothing is handed
		// over twice in one app session.
		await f.announce("local");
		expect(f.choose).toHaveBeenCalledTimes(2);
		stop();
	});

	it("hands nothing to a backend that predates manager links", async () => {
		const f = fixture([
			{
				...managedAgentFixture({ id: "worker-1" }),
				managerChoice: { agentId: "lead" },
			},
		]);
		f.read.mockResolvedValueOnce({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(),
			choices: false,
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.choose).not.toHaveBeenCalled();
		expect(f.agent("worker-1")).toMatchObject({
			runParent: lead,
			managerChoice: { agentId: "lead" },
		});
		stop();
	});

	it("retries a failed read on the backstop only, with backoff", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		f.read
			.mockRejectedValueOnce(new Error("backend restarting"))
			.mockRejectedValueOnce(new Error("still restarting"));
		const stop = installAgentManagerLinkSync(f.deps);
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
		const stop = installAgentManagerLinkSync(f.deps);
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
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2]);
		expect(f.recorded).toHaveLength(1);
		await f.tick();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2, 128]);
		stop();
	});

	it("retries an Agent whose facts the backend could not read", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
		]);
		f.read.mockResolvedValueOnce({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(["worker-2"]),
			choices: true,
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.recorded[0]?.get("worker-1")).toEqual({ runParent: lead });
		await f.tick();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["local", ["worker-2"]],
		]);
		stop();
	});

	it("records an answer again when a later write of the Agent list drops it", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")?.runParent).toEqual(lead);
		// A rehydration from storage written before the answer.
		f.setAgents([managedAgentFixture({ id: "worker-1" })]);
		await settle();
		expect(f.agent("worker-1")?.runParent).toEqual(lead);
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
			value: Awaited<ReturnType<AgentManagerLinkSyncDependencies["read"]>>,
		) => void = () => undefined;
		f.read.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const stop = installAgentManagerLinkSync(f.deps);
		stop();
		answer({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(),
			choices: true,
		});
		await settle();
		expect(f.recorded).toEqual([]);
	});
});
