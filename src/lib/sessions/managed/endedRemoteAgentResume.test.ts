import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({ backend: vi.fn(), here: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeStart", () => ({
	startEndedAgentRuntime: mocks.backend,
}));
vi.mock("@/lib/sessions/launch/managedAgentFirstStart", async (original) => ({
	...(await original<object>()),
	startEndedRemoteAgent: mocks.here,
}));

import { resumeEndedRemoteAgent } from "@/lib/sessions/managed/endedRemoteAgentResume";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, stopFenceFixture } from "@/test/agentFixtures";

function sshAgent(backendProfileId?: string, patch?: Partial<Agent>): Agent {
	return agentFixture({
		id: "agent-1",
		sessionId: "session-1",
		sessionKind: "ssh",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "host-1",
			sessionId: "session-1",
			workspaceId: "project-1",
			createIdempotencyKey: "create-1",
			commandBridgeNonce: "bridge-1",
			stopFence: stopFenceFixture(),
			...(backendProfileId ? { backendProfileId } : {}),
		},
		...patch,
	});
}
const run = (agent: Agent, conversationId?: string) => {
	useStore.setState({ agents: [agent] });
	return resumeEndedRemoteAgent(agent.id, "agent:agent-1", conversationId);
};

describe("an ended Agent on an SSH Host", () => {
	beforeEach(() => vi.resetAllMocks());

	it.each([
		["resumes its conversation", " conversation-1 ", "conversation-1"],
		["starts fresh", undefined, undefined],
	])("%s through the backend that placed it", async (_name, asked, sent) => {
		await expect(run(sshAgent("profile-1"), asked)).resolves.toBe(true);
		expect(mocks.backend).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"profile-1",
			"session-1",
			sent,
		);
		expect(mocks.here).not.toHaveBeenCalled();
	});

	it.each([
		["resumes its conversation", "conversation-1"],
		["starts fresh", undefined],
	])("%s here when only this app keeps its session", async (_name, asked) => {
		await expect(run(sshAgent(), asked)).resolves.toBe(true);
		expect(mocks.here).toHaveBeenCalledExactlyOnceWith("agent-1", "agent:agent-1", asked);
		expect(mocks.backend).not.toHaveBeenCalled();
	});

	it.each<[string, Agent, string | undefined]>([
		["on this computer", managedAgentFixture({ id: "agent-1" }), "conversation-1"],
		["whose conversation is not known", sshAgent("profile-1"), " "],
		["that would lose its conversation", sshAgent("profile-1", { conversationId: "conversation-1" }), undefined],
		["that would lose its conversation here", sshAgent(undefined, { conversationId: "conversation-1" }), undefined],
	])("leaves an Agent %s alone", async (_name, agent, asked) => {
		await expect(run(agent, asked)).resolves.toBe(false);
		expect(mocks.backend).not.toHaveBeenCalled();
		expect(mocks.here).not.toHaveBeenCalled();
	});
});
