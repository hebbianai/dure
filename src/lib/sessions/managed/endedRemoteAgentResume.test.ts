import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	ended: vi.fn(),
	follow: vi.fn(),
	here: vi.fn(),
	inspect: vi.fn(),
	stopped: vi.fn(),
	wake: vi.fn(),
}));
vi.mock("@/lib/agents/agentRuntimeStart", () => ({
	followCommittedRuntime: mocks.follow,
	startStoppedAgentRuntime: mocks.stopped,
}));
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<object>()),
	createDureAgentRuntimeClient: () => ({ inspect: mocks.inspect }),
}));
vi.mock("@/lib/sessions/managed/managedClosedLineageWake", () => ({
	wakeClosedManagedLineage: mocks.wake,
	isClosedManagedSourceLineage: () => false,
}));
vi.mock("@/lib/sessions/launch/managedAgentFirstStart", async (original) => ({
	...(await original<object>()),
	requireRemoteSessionEnded: mocks.ended,
	startEndedRemoteAgent: mocks.here,
}));

import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	resumeEndedRemoteAgent,
	startEndedRemoteAgentFresh,
} from "@/lib/sessions/managed/endedRemoteAgentResume";
import { useStore } from "@/store";
import {
	agentFixture,
	managedAgentFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

function sshAgent(backendProfileId?: string): Agent {
	return agentFixture({
		id: "agent-1",
		sessionId: "session-1",
		sessionKind: "ssh",
		conversationId: "conversation-1",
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
	});
}
const resume = (agent: Agent, conversationId = "conversation-1") => {
	useStore.setState({ agents: [agent] });
	return resumeEndedRemoteAgent(agent.id, "agent:agent-1", conversationId);
};

describe("startEndedRemoteAgentFresh", () => {
	beforeEach(() => vi.resetAllMocks());
	const fresh = (agent: Agent) => {
		useStore.setState({ agents: [agent] });
		return startEndedRemoteAgentFresh(agent.id);
	};
	const placed = (): Agent => ({
		...sshAgent("profile-1"),
		conversationId: undefined,
	});

	it("has the backend that placed the Agent start it, once the Host says the session ended", async () => {
		mocks.stopped.mockResolvedValue(false);
		mocks.wake.mockResolvedValue({ state: "stable" });
		await expect(fresh(placed())).resolves.toBe(true);
		expect(mocks.wake).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			null,
			"session-1",
		);
		expect(mocks.ended).toHaveBeenCalledBefore(mocks.stopped);

		mocks.wake.mockClear();
		mocks.ended.mockRejectedValue(new Error("still ready"));
		await expect(fresh(placed())).rejects.toThrow("still ready");
		expect(mocks.wake).not.toHaveBeenCalled();
	});

	it("shows the session another window started meanwhile", async () => {
		const running = {
			state: "stable",
			interactionProfile: "native_cli",
			sessionId: "session-2",
			providerConversationRef: null,
		};
		mocks.stopped.mockResolvedValue(false);
		mocks.wake.mockRejectedValue(new Error("conflict"));
		mocks.inspect.mockResolvedValue(running);
		await expect(fresh(placed())).resolves.toBe(true);
		expect(mocks.follow).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			running,
			"profile-1",
		);
	});

	it.each([
		["with a conversation", sshAgent("profile-1")],
		["only this app keeps", { ...sshAgent(), conversationId: undefined }],
		["on this computer", managedAgentFixture({ id: "agent-1" })],
	])("leaves an Agent %s alone", async (_name, agent) => {
		await expect(fresh(agent)).resolves.toBe(false);
		expect(mocks.ended).not.toHaveBeenCalled();
		expect(mocks.wake).not.toHaveBeenCalled();
	});
});

describe("resumeEndedRemoteAgent", () => {
	beforeEach(() => vi.resetAllMocks());

	it("has the backend that placed the Agent wake its conversation", async () => {
		mocks.stopped.mockResolvedValue(false);
		mocks.wake.mockResolvedValue({ state: "stable" });
		await expect(resume(sshAgent("profile-1"))).resolves.toBe(true);
		expect(mocks.wake).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"conversation-1",
			"session-1",
		);
		expect(mocks.here).not.toHaveBeenCalled();
	});

	it("starts one the backend had already put to rest, stopped or parked, once", async () => {
		mocks.stopped.mockResolvedValue(true);
		await expect(resume(sshAgent("profile-1"))).resolves.toBe(true);
		expect(mocks.stopped).toHaveBeenCalledExactlyOnceWith("agent-1", "profile-1");
		expect(mocks.wake).not.toHaveBeenCalled();
	});

	it("asks the backend for nothing unless the Host says the session ended", async () => {
		mocks.ended.mockRejectedValue(new Error("still ready"));
		await expect(resume(sshAgent("profile-1"))).rejects.toThrow("still ready");
		expect(mocks.stopped).not.toHaveBeenCalled();
		expect(mocks.wake).not.toHaveBeenCalled();
	});

	it("refuses another conversation than the Agent's, which the backend would not bring back", async () => {
		await expect(resume(sshAgent("profile-1"), "conversation-2")).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(mocks.stopped).not.toHaveBeenCalled();
		expect(mocks.wake).not.toHaveBeenCalled();
	});

	describe("when the backend refuses", () => {
		const refusal = new DureBackendRequestError(
			"agent_runtime_repair_required",
			"agent_runtime_repair_required",
			{ kind: "remote" } as never,
		);
		beforeEach(() => {
			mocks.stopped.mockResolvedValue(false);
			mocks.wake.mockRejectedValue(refusal);
		});

		it("gives the reason it keeps with the parked change", async () => {
			mocks.inspect.mockResolvedValue({
				state: "repair_required",
				operationId: "operation-1",
				failureKind: "launch_failed",
				providerCode: "hmux_managed_conversation_writer_conflict",
				targetExecutionProfile: { kind: "provider_default" },
			});
			await expect(resume(sshAgent("profile-1"))).rejects.toThrow(
				/^hmux_managed_conversation_writer_conflict$/,
			);
		});

		it("shows the session another window started meanwhile", async () => {
			const running = {
				state: "stable",
				interactionProfile: "native_cli",
				sessionId: "session-2",
				providerConversationRef: "conversation-1",
			};
			mocks.inspect.mockResolvedValue(running);
			await expect(resume(sshAgent("profile-1"))).resolves.toBe(true);
			expect(mocks.follow).toHaveBeenCalledExactlyOnceWith(
				"agent-1",
				running,
				"profile-1",
			);
		});

		it.each([
			["still names the ended session", async () => ({ state: "stable", interactionProfile: "native_cli", sessionId: "session-1", providerConversationRef: "conversation-1" })],
			["runs another conversation", async () => ({ state: "stable", interactionProfile: "native_cli", sessionId: "session-2", providerConversationRef: "conversation-2" })],
			["can't be read", async () => Promise.reject(new Error("offline"))],
		])("keeps the refusal when the runtime %s", async (_name, inspect) => {
			mocks.inspect.mockImplementation(inspect);
			await expect(resume(sshAgent("profile-1"))).rejects.toBe(refusal);
			expect(mocks.follow).not.toHaveBeenCalled();
		});
	});

	it("does not blame a parked change for another error", async () => {
		const offline = new Error("offline");
		mocks.stopped.mockResolvedValue(false);
		mocks.wake.mockRejectedValue(offline);
		mocks.inspect.mockResolvedValue({
			state: "repair_required",
			operationId: "operation-1",
			failureKind: "launch_failed",
			providerCode: "older_failure",
			targetExecutionProfile: { kind: "provider_default" },
		});
		await expect(resume(sshAgent("profile-1"))).rejects.toBe(offline);
	});

	it("starts a session here when only this app keeps the Agent's", async () => {
		await expect(resume(sshAgent())).resolves.toBe(true);
		expect(mocks.here).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"agent:agent-1",
			"conversation-1",
		);
		expect(mocks.wake).not.toHaveBeenCalled();
	});

	it.each([
		["on this computer", managedAgentFixture({ id: "agent-1" }), "conversation-1"],
		["whose conversation is not known", sshAgent("profile-1"), " "],
	])("leaves an Agent %s alone", async (_name, agent, conversationId) => {
		await expect(resume(agent, conversationId)).resolves.toBe(false);
		expect(mocks.stopped).not.toHaveBeenCalled();
		expect(mocks.here).not.toHaveBeenCalled();
	});
});
