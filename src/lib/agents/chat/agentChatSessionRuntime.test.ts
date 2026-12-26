import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
} from "@/lib/agents/chat/agentChatSubmission";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import type { DureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { conversationClientFixture } from "@/test/agentConversationClientFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { acquireAgentChatSession, resumeAgentChat, sendAgentChatMessage } from "./agentChatSessionRuntime";

const fixture = vi.hoisted(() => ({
	client: undefined as DureAgentConversationClient | undefined,
	stored: undefined as Map<string, AgentChatSubmission> | undefined,
	startStopped: vi.fn(),
}));
vi.mock("@/lib/agents/agentRuntimeStart", () => ({
	startStoppedAgentRuntime: fixture.startStopped,
}));
vi.mock("@/lib/ipc/dureAgentConversation", async (importOriginal) => ({
	...(await importOriginal<object>()),
	createDureAgentConversationClient: () => fixture.client,
}));
vi.mock("./agentChatSubmissionStore", async () => {
	const { memorySubmissionStore } = await import(
		"@/test/agentConversationClientFixture"
	);
	const { store, stored } = memorySubmissionStore();
	fixture.stored = stored;
	return { agentChatSubmissionStore: store };
});
vi.mock("@/store", () => ({
	useStore: {
		getState: () => ({
			agents: [], projects: [], structuredAgentRuntimeTiers: {},
			sshHosts: [{ id: "host-id", name: "Build room", host: "backend.example.test", user: "dure", port: 22 }],
		}),
		subscribe: () => () => {},
	},
}));
beforeEach(() => {
	fixture.stored?.clear();
	// A runtime that runs, unless a case says otherwise.
	fixture.startStopped.mockReset().mockResolvedValue(false);
});

describe("sendAgentChatMessage", () => {
	// The window keeps one client per backend profile, so each case names its own.
	const message = (text: string, backendProfileId: string) =>
		sendAgentChatMessage({
			agentId: "agent-1",
			profile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: "interaction-1",
			},
			text,
		});

	it("sends once from a ready page while its subscription keeps timing out", async () => {
		vi.useFakeTimers();
		const page = { ...chatComposerSessionFixture("claude").page!, liveText: [] };
		const startTurn = vi.fn<DureAgentConversationClient["startTurn"]>().mockResolvedValue("accepted");
		fixture.client = conversationClientFixture(() => page, { startTurn });
		const subscribe = vi.spyOn(fixture.client, "subscribe");
		const lease = acquireAgentChatSession({
			agentId: "agent-1", backendProfileId: "ready-send", interactionSessionId: "interaction-1",
		});
		try {
			await vi.advanceTimersByTimeAsync(0);
			const timeout = new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" });
			subscribe.mockRejectedValue(timeout);
			subscribe.mock.calls[0][1]({ kind: "error", error: timeout });
			await vi.advanceTimersByTimeAsync(750);
			expect(subscribe).toHaveBeenCalledTimes(3);
			expect(lease.controller.getSnapshot()).toMatchObject({ phase: "ready", reconnecting: true });
			const result = message("Continue", "ready-send").catch((error: Error) => error.message);
			await vi.advanceTimersByTimeAsync(15_000);
			expect.soft(await result).toEqual({ delivery: "sent" });
			expect(startTurn).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ input: "Continue" }), expect.anything(), undefined);
		} finally {
			lease.release();
			await vi.advanceTimersByTimeAsync(5_000);
			vi.useRealTimers();
		}
	});

	it("wakes a hidden transcript for an outside send and retries it once on the same session", async () => {
		vi.useFakeTimers();
		const page = { ...chatComposerSessionFixture("claude").page!, liveText: [] };
		const startTurn = vi.fn<DureAgentConversationClient["startTurn"]>().mockResolvedValue("accepted");
		fixture.client = conversationClientFixture(() => page, { startTurn });
		const late = new DureBackendRequestError("backend_request_deadline_exceeded", "late", {
			kind: "operation", disposition: "retry_same",
		});
		const subscribe = vi.spyOn(fixture.client, "subscribe").mockRejectedValueOnce(late).mockRejectedValueOnce(late);
		const lease = acquireAgentChatSession({
			agentId: "agent-1", backendProfileId: "hidden-send", interactionSessionId: "interaction-1",
		});
		try {
			vi.stubGlobal("document", Object.assign(new EventTarget(), { visibilityState: "hidden" }));
			await vi.advanceTimersByTimeAsync(1_000);
			expect(subscribe).toHaveBeenCalledOnce();
			const delivery = message("Continue", "hidden-send");
			await vi.advanceTimersByTimeAsync(1_000);
			expect(startTurn).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ input: "Continue" }), expect.anything(), undefined);
			expect(await delivery).toEqual({ delivery: "sent" });
			expect(subscribe).toHaveBeenCalledTimes(3);
		} finally {
			lease.release();
			vi.unstubAllGlobals();
			vi.useRealTimers();
		}
	});

	it("names a slow server by its SSH Host in the transcript", async () => {
		vi.useFakeTimers();
		const page = { ...chatComposerSessionFixture("claude").page!, liveText: [] };
		const route = testDureBackendRouteAuthority("backend", "one", "host-id");
		const late = new DureBackendRequestError("backend_request_deadline_exceeded", "late", {
			kind: "operation", disposition: "retry_same",
		});
		fixture.client = conversationClientFixture(() => page, { subscribe: vi.fn().mockRejectedValue(late) }, route);
		const lease = acquireAgentChatSession({
			agentId: "agent-1", backendProfileId: "host-id", interactionSessionId: "interaction-1",
		});
		try {
			await vi.advanceTimersByTimeAsync(10_000);
			expect(lease.controller.getSnapshot()).toMatchObject({ backendWait: "busy", backendServer: "Build room" });
		} finally {
			lease.release();
			await vi.advanceTimersByTimeAsync(5_000);
			vi.useRealTimers();
		}
	});

	it("is refused once by the backend and not held back by a send retained in the pane", async () => {
		const page = { ...chatComposerSessionFixture("claude").page!, liveText: [] };
		const startTurn = vi
			.fn<DureAgentConversationClient["startTurn"]>()
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					"agent_conversation_not_found",
					"agent_conversation_not_found",
					{ kind: "operation", disposition: "terminal" },
				),
			)
			.mockResolvedValue("accepted");
		fixture.client = conversationClientFixture(() => page, { startTurn });
		// A send the pane kept as unconfirmed, as an earlier refusal left it.
		const retained: AgentChatSubmission = {
			agentId: "agent-1",
			kind: "start",
			routeAuthority: testDureBackendRouteAuthority("backend", "one"),
			request: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				runtime: page.binding.runtime,
				turnId: "chat-turn-earlier",
				clientMessageId: "chat-message-earlier",
				input: "refused earlier",
				requestedAtMs: 1,
			},
		};
		fixture.stored?.set(agentChatSubmissionKey(retained), retained);

		await expect(message("first", "local")).rejects.toMatchObject({
			code: "agent_conversation_not_found",
		});
		await expect(message("reviewed", "local")).resolves.toEqual({
			delivery: "sent",
		});
		expect(startTurn.mock.calls.map(([request]) => request.input)).toEqual([
			"first",
			"reviewed",
		]);
		expect([...(fixture.stored?.values() ?? [])]).toEqual([retained]);
	});

	it("is queued when a turn started between the read and the write", async () => {
		const page = { ...chatComposerSessionFixture("claude").page!, liveText: [] };
		const startTurn = vi
			.fn<DureAgentConversationClient["startTurn"]>()
			.mockRejectedValue(
				new DureBackendRequestError(
					"agent_conversation_conflict",
					"agent_conversation_conflict",
					{ kind: "operation", disposition: "stale_generation" },
				),
			);
		const enqueueTurn = vi.fn<DureAgentConversationClient["enqueueTurn"]>(
			async (intent) => ({
				intent,
				state: "queued",
				timelineCursor: { epoch: "timeline-1", sequence: 1 },
			}),
		);
		fixture.client = conversationClientFixture(() => page, {
			startTurn,
			enqueueTurn,
		});

		await expect(message("first", "boundary")).resolves.toEqual({
			delivery: "queued",
		});
		expect(enqueueTurn.mock.calls.map(([request]) => request.input)).toEqual([
			"first",
		]);
		expect(fixture.stored?.size).toBe(0);
	});
});

describe("resumeAgentChat (#3631)", () => {
	// The window keeps one client per backend profile, so each case names its own.
	const resume = (backendProfileId: string) =>
		resumeAgentChat("agent-1", {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId: "interaction-1",
		});
	const exited = (): AgentTimelinePageV1 => ({
		...chatComposerSessionFixture("claude").page!,
		liveText: [],
		rows: [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "exit-1",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					createdAtMs: 1,
					body: { type: "lifecycle", state: "session_exited", detail: null },
				},
			},
		],
	});
	const conflict = () =>
		new DureBackendRequestError(
			"agent_conversation_conflict",
			"agent_conversation_conflict",
			{ kind: "operation", disposition: "stale_generation" },
		);

	it("starts a Chat whose runtime does not run without asking its conversation", async () => {
		const recover = vi.fn<DureAgentConversationClient["recover"]>();
		fixture.client = conversationClientFixture(exited, { recover });
		fixture.startStopped.mockResolvedValue(true);
		await resume("stopped");
		expect(fixture.startStopped).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"stopped",
		);
		expect(recover).not.toHaveBeenCalled();
	});

	it("runs the composer's own Resume of a Chat whose provider ended by itself", async () => {
		const page = exited();
		const recover = vi.fn<DureAgentConversationClient["recover"]>(
			async (binding) => ({
				...binding,
				runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
			}),
		);
		fixture.client = conversationClientFixture(() => page, { recover });
		await resume("exited");
		// It was read as running once, before its conversation was asked.
		expect(fixture.startStopped).toHaveBeenCalledExactlyOnceWith(
			"agent-1",
			"exited",
		);
		expect(recover).toHaveBeenCalledExactlyOnceWith(
			page.binding,
			expect.anything(),
		);
	});

	it("rejects with what the Resume was refused, in the composer's words", async () => {
		fixture.client = conversationClientFixture(exited, {
			recover: vi.fn(() => Promise.reject(conflict())),
		});
		await expect(resume("refused")).rejects.toThrow(
			t("agents.chat.error.conflict"),
		);
	});

	it("rejects with the refusal of a start that failed", async () => {
		const recover = vi.fn<DureAgentConversationClient["recover"]>();
		fixture.client = conversationClientFixture(exited, { recover });
		const refused = new Error("agent_runtime_repair_required");
		fixture.startStopped.mockRejectedValue(refused);
		await expect(resume("unstartable")).rejects.toBe(refused);
		expect(recover).not.toHaveBeenCalled();
	});
});
