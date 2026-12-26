// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent, AgentRuntimeBindingV1 } from "@/types";

const mocks = vi.hoisted(() => ({
	startAgentFirstSessionInPane: vi.fn(),
	recoverManagedConversationPane: vi.fn(),
	resumeAgentChat: vi.fn(),
	recoverExited: vi.fn(),
}));

vi.mock("@/lib/sessions/managed/managedConversationLaunch", () => ({
	recoverExitedManagedConversationPane: mocks.recoverExited,
}));

vi.mock("@/lib/agents/chat/agentChatSessionRuntime", () => ({
	resumeAgentChat: mocks.resumeAgentChat,
}));

vi.mock("@/lib/sessions/launch/managedAgentFirstStart", async (importOriginal) => {
	const actual =
		await importOriginal<
			typeof import("@/lib/sessions/launch/managedAgentFirstStart")
		>();
	return {
		...actual,
		startAgentFirstSessionInPane: mocks.startAgentFirstSessionInPane,
	};
});

vi.mock("@/lib/sessions/managed/managedConversationRecovery", () => ({
	recoverManagedConversationPane: mocks.recoverManagedConversationPane,
}));

import { resumeEndedAgent, useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";

const sshNeverStartedBinding: AgentRuntimeBindingV1 = {
	schemaVersion: 1,
	runtime: "hmux_managed_v1",
	source: "ssh",
	hostId: "host-1",
	sessionId: "agent-1",
	workspaceId: "project-1",
	createIdempotencyKey: "create-1",
	commandBridgeNonce: "bridge-1",
};

function agentWith(runtimeBinding: AgentRuntimeBindingV1): Agent {
	return agentFixture({
		id: "agent-1",
		sessionId: "agent-1",
		sessionKind: "ssh",
		conversationId: "conv-1",
		runtimeBinding,
	});
}

describe("useEndedSessionRecovery", () => {
	beforeEach(() => {
		mocks.startAgentFirstSessionInPane.mockReset().mockResolvedValue(true);
		mocks.recoverManagedConversationPane.mockReset().mockResolvedValue(undefined);
		mocks.resumeAgentChat.mockReset().mockResolvedValue(undefined);
	});

	it("starts a never-created SSH Agent via Resume and exposes startSession for Reconnect", async () => {
		const neverStarted = agentWith(sshNeverStartedBinding);
		const { result } = renderHook(() =>
			useEndedSessionRecovery(neverStarted, {
				showAgent: vi.fn(),
				close: vi.fn(),
			}),
		);

		expect(result.current.recovery.startSession).toBeTypeOf("function");
		await result.current.recovery.resume();
		expect(mocks.startAgentFirstSessionInPane).toHaveBeenCalledExactlyOnceWith(
			neverStarted.id,
			`agent:${neverStarted.id}`,
		);
		expect(mocks.recoverManagedConversationPane).not.toHaveBeenCalled();

		await result.current.recovery.startSession?.();
		expect(mocks.startAgentFirstSessionInPane).toHaveBeenCalledTimes(2);
	});

	it("recovers an already-created SSH Agent without exposing startSession", async () => {
		const started = agentWith({
			...sshNeverStartedBinding,
			stopFence: stopFenceFixture(),
		});
		const { result } = renderHook(() =>
			useEndedSessionRecovery(started, {
				showAgent: vi.fn(),
				close: vi.fn(),
			}),
		);

		expect(result.current.recovery.startSession).toBeUndefined();
		await result.current.recovery.resume();
		expect(mocks.recoverManagedConversationPane).toHaveBeenCalledExactlyOnceWith(
			started.id,
			`agent:${started.id}`,
			"conv-1",
		);
		expect(mocks.startAgentFirstSessionInPane).not.toHaveBeenCalled();
	});

	it("resumes in the Agent's own pane when the surface names one, as Resume away from it does without", async () => {
		const started = agentWith({
			...sshNeverStartedBinding,
			stopFence: stopFenceFixture(),
		});
		const { result } = renderHook(() =>
			useEndedSessionRecovery(started, {
				paneId: "pane-7",
				showAgent: vi.fn(),
				close: vi.fn(),
			}),
		);
		await result.current.recovery.resume();
		expect(mocks.recoverManagedConversationPane).toHaveBeenCalledExactlyOnceWith(started.id, "pane-7", "conv-1");
		await resumeEndedAgent(started);
		expect(mocks.recoverManagedConversationPane).toHaveBeenLastCalledWith(started.id, `agent:${started.id}`, "conv-1");
	});

	it("starts afresh an Agent that stopped at its sign-in before it had a conversation (#4173)", async () => {
		const agent = managedAgentFixture({
			id: "agent-1", sessionId: "s-1", projectId: "p-1", conversationId: undefined,
			runtimeBinding: managedBindingFixture({ sessionId: "s-1", workspaceId: "ws-1", stopFence: stopFenceFixture() }),
		});
		const surface = { showAgent: vi.fn(), close: vi.fn() };
		const project = { id: "p-1", name: "api", path: "/app", kind: "local" };
		const recovery = () => renderHook(() => useEndedSessionRecovery(agent, surface)).result.current.recovery;
		useStore.setState({ projects: [project] as never, hmuxSessionMetadata: {} });
		expect(recovery().unresumable).toBe(true);
		useStore.setState({
			hmuxSessionMetadata: {
				[hmuxSessionMetadataKey("ws-1", "s-1")]: { failure: { code: "provider_exited_at_sign_in" } },
			} as never,
		});
		expect(recovery().unresumable).toBeUndefined();
		await recovery().resume();
		expect(mocks.recoverExited).toHaveBeenCalledExactlyOnceWith({
			agentId: "agent-1", panelId: "agent:agent-1", target: { kind: "fresh" },
		});
		expect(mocks.recoverManagedConversationPane).not.toHaveBeenCalled();
		useStore.setState({ projects: [] });
		expect(recovery().unresumable).toBe(true);
		useStore.setState({ hmuxSessionMetadata: {} });
	});

	it("runs a Chat's own Resume, which has no terminal session to bring back (#3631)", async () => {
		const interactionProfile = {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		} as const;
		const chat = agentFixture({
			id: "agent-chat",
			conversationId: "conv-1",
			interactionProfile,
		});
		const refused = new Error("The session changed underneath this action. Try again.");
		mocks.resumeAgentChat.mockRejectedValueOnce(refused);
		// What the Chat's Resume was refused is what its callers are given.
		await expect(resumeEndedAgent(chat)).rejects.toBe(refused);
		await resumeEndedAgent(chat);
		expect(mocks.resumeAgentChat).toHaveBeenLastCalledWith("agent-chat", interactionProfile);
		expect(mocks.recoverManagedConversationPane).not.toHaveBeenCalled();
		expect(mocks.startAgentFirstSessionInPane).not.toHaveBeenCalled();
	});
});
