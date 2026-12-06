import { afterEach, describe, expect, it, vi } from "vitest";
import { chooseAgentManagers } from "@/lib/agents/agentManagerChoiceState";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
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

const before = useStore.getState().agents;
afterEach(() => useStore.setState({ agents: before }));

const choiceOf = (id: string) =>
	useStore.getState().agents.find((agent) => agent.id === id)?.managerChoice;

describe("chooseAgentManagers", () => {
	it("asks each backend that runs some of the agents once, and records what it confirmed", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
				managedAgentFixture({ id: "worker-2" }),
				chatAgent("remote-worker", "remote-a"),
			],
		});
		const choose = vi.fn(async () => undefined);
		const failures = await chooseAgentManagers(
			["worker-1", "lead", "remote-worker", "worker-2"],
			{ agentId: "lead" },
			choose,
		);
		expect(failures).toEqual([]);
		// The manager itself is never put under itself.
		expect(choose.mock.calls).toEqual([
			["local", ["worker-1", "worker-2"], { agentId: "lead" }],
			["remote-a", ["remote-worker"], { agentId: "lead" }],
		]);
		for (const id of ["worker-1", "worker-2", "remote-worker"]) {
			expect(choiceOf(id)).toEqual({ agentId: "lead" });
		}
		expect(choiceOf("lead")).toBeUndefined();
	});

	it("keeps a later move when an earlier one is refused", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
			],
		});
		let refuse: (error: Error) => void = () => undefined;
		const first = chooseAgentManagers(
			["worker-1"],
			{ agentId: "lead" },
			() =>
				new Promise((_, reject) => {
					refuse = reject;
				}),
		);
		await chooseAgentManagers(
			["worker-1"],
			{ topLevel: true },
			async () => undefined,
		);
		refuse(new Error("refused"));
		expect(await first).toEqual([
			{ reason: "failed", agentIds: ["worker-1"], message: "refused" },
		]);
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });
	});

	it("shows the move at once, before any backend answers", () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
			],
		});
		void chooseAgentManagers(
			["worker-1"],
			{ agentId: "lead" },
			() => new Promise(() => undefined),
		);
		expect(choiceOf("worker-1")).toEqual({ agentId: "lead" });
	});

	it("puts an agent back where it was when no backend runs it, its backend is older or refuses", async () => {
		useStore.setState({
			agents: [
				{
					...managedAgentFixture({ id: "unbacked" }),
					runtimeBinding: undefined,
				},
				managedAgentFixture({ id: "worker-1" }),
				{
					...chatAgent("old-worker", "old-remote"),
					managerChoice: { agentId: "lead" },
				},
				chatAgent("busy-worker", "busy-remote"),
			],
		});
		const choose = vi.fn(async (profileId: string) => {
			if (profileId === "old-remote") {
				throw new DureBackendRequestError(
					"backend_transport_capability_missing",
					"missing",
					{ kind: "transport" },
					{ capability: "agent_manager.v1" },
				);
			}
			if (profileId === "busy-remote") {
				throw new DureBackendRequestError(
					"backend_busy",
					"The backend is busy.",
					{ kind: "operation", disposition: "retry_same" },
				);
			}
			return undefined;
		});
		const failures = await chooseAgentManagers(
			["unbacked", "worker-1", "old-worker", "busy-worker"],
			{ topLevel: true },
			choose,
		);
		expect(failures).toEqual(
			expect.arrayContaining([
				{ reason: "no_backend", agentIds: ["unbacked"] },
				{ reason: "backend_outdated", agentIds: ["old-worker"] },
				{
					reason: "failed",
					agentIds: ["busy-worker"],
					message: "The backend is busy.",
				},
			]),
		);
		expect(failures).toHaveLength(3);
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });
		expect(choiceOf("old-worker")).toEqual({ agentId: "lead" });
		for (const id of ["unbacked", "busy-worker"]) {
			expect(choiceOf(id)).toBeUndefined();
		}
	});
});
