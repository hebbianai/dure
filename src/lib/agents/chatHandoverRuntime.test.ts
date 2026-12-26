import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import {
	applyChatHandoverNow,
	localNativeAgentViewPort,
	requestChatHandover,
	setNativeAgentView,
	waitingChatMove,
} from "@/lib/agents/chatHandoverRuntime";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({ atRest: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	transitionAgentRuntimeAtRest: (...args: unknown[]) => mocks.atRest(...args),
}));

const AGENT_ID = "agent-claude";
const target = { agentId: AGENT_ID };

const kept = (
	choice: AgentRuntimeAtRestV1["choice"],
	cause?: string,
): AgentRuntimeAtRestV1 => ({
	changeId: "change-1",
	askedRevision: 7,
	choice,
	askedAtMs: 1_000,
	deadlineMs: 2_000,
	...(cause !== undefined && { cause }),
});
const move = kept({ interactionProfile: "structured_protocol" });

function sourceBusy(revision = 7) {
	const code = "agent_runtime_source_busy";
	return new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError(code, "busy", {
			schemaVersion: 1,
			kind: "invalid",
			code,
			message: "busy",
		} as never),
		revision,
	);
}

function current(): Agent | undefined {
	return useStore.getState().agents.find((agent) => agent.id === AGENT_ID);
}

/** What the agent's backend keeps, as the app's record shows it. */
function backendKeeps(atRest: AgentRuntimeAtRestV1 | undefined) {
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			agent.id === AGENT_ID ? { ...agent, atRest } : agent,
		),
	}));
}

beforeEach(() => {
	mocks.atRest.mockReset();
	useStore.setState({
		agents: [
			managedAgentFixture({
				id: AGENT_ID,
				provider: "claude",
				sessionId: "session-claude",
				conversationId: "conversation-1",
			}),
		],
	});
});

describe("a terminal agent's move into Chat", () => {
	it("moves an agent at rest at once", async () => {
		mocks.atRest.mockResolvedValue({ kind: "applied", result: {} });
		await expect(requestChatHandover(target)).resolves.toEqual({
			kind: "completed",
		});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT_ID,
			edit: { chat: true },
		});
	});

	it("waits at a busy agent's backend, and ends nothing", async () => {
		mocks.atRest.mockResolvedValue({ kind: "waits", atRest: move });
		await expect(requestChatHandover(target)).resolves.toEqual({
			kind: "scheduled",
		});
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT_ID,
			edit: { chat: true },
		});
	});

	it("names the agent's backend for a surface that knows it", async () => {
		mocks.atRest.mockResolvedValue({ kind: "waits", atRest: move });
		await requestChatHandover({ agentId: AGENT_ID, backendProfileId: "local" });
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT_ID,
			backendProfileId: "local",
			edit: { chat: true },
		});
	});

	it("is refused as busy by a backend that keeps no move, and nothing waits", async () => {
		mocks.atRest.mockRejectedValue(sourceBusy());
		await expect(requestChatHandover(target)).rejects.toBeInstanceOf(
			DureAgentRuntimeSourceActiveError,
		);
		expect(waitingChatMove(current())).toBeUndefined();
	});

	it("is asked for once at a time", async () => {
		let answer: (value: unknown) => void = () => {};
		mocks.atRest.mockReturnValue(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		const first = requestChatHandover(target);
		await expect(requestChatHandover(target)).rejects.toThrow(
			"chat_handover_in_progress",
		);
		answer({ kind: "applied", result: {} });
		await first;
		expect(mocks.atRest).toHaveBeenCalledOnce();
	});

	it("shows while the backend keeps it, and why it ended without applying", () => {
		expect(waitingChatMove(undefined)).toBeUndefined();
		expect(
			waitingChatMove({ atRest: kept({ model: { id: "opus" } }) }),
		).toBeUndefined();
		expect(waitingChatMove({ atRest: move })).toEqual({});
		expect(
			waitingChatMove({
				atRest: kept(
					{ interactionProfile: "structured_protocol" },
					"deadline_passed",
				),
			}),
		).toEqual({ cause: "deadline_passed" });
	});

	it("is taken out alone, leaving what else waits to its backend", async () => {
		backendKeeps(
			kept({ interactionProfile: "structured_protocol", effort: { id: "low" } }),
		);
		mocks.atRest.mockResolvedValue({ kind: "applied", result: {} });
		await localNativeAgentViewPort(target).cancelChat();
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT_ID,
			edit: { chat: "drop" },
		});
	});

	it("asks nothing of the backend when no move waits", async () => {
		await localNativeAgentViewPort(target).cancelChat();
		expect(mocks.atRest).not.toHaveBeenCalled();
	});

	it("applies at once only on the explicit choice, with what else waits", async () => {
		backendKeeps(move);
		mocks.atRest.mockResolvedValue({ kind: "applied", result: {} });
		await applyChatHandoverNow(target);
		expect(mocks.atRest).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT_ID,
			edit: { chat: true },
			now: true,
		});
	});

	it("remembers the observer view on the agent record, including explicit terminal from unset", () => {
		expect(current()?.nativeView).toBeUndefined();
		setNativeAgentView(AGENT_ID, "terminal");
		expect(current()?.nativeView).toBe("terminal");
		setNativeAgentView(AGENT_ID, "conversation");
		expect(current()?.nativeView).toBe("conversation");
		setNativeAgentView(AGENT_ID, "terminal");
		expect(current()?.nativeView).toBe("terminal");
	});
});
