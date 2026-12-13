import { describe, expect, it, vi } from "vitest";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
} from "@/lib/agents/chat/agentChatSubmission";
import type { DureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { conversationClientFixture } from "@/test/agentConversationClientFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { sendAgentChatMessage } from "./agentChatSessionRuntime";

const fixture = vi.hoisted(() => ({
	client: undefined as DureAgentConversationClient | undefined,
	stored: undefined as Map<string, AgentChatSubmission> | undefined,
}));
vi.mock("@/lib/ipc/dureAgentConversation", () => ({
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
vi.mock("@/store", () => ({ useStore: { getState: () => ({ agents: [] }) } }));

describe("sendAgentChatMessage", () => {
	it("is refused once by the backend and not held back by a send retained in the pane", async () => {
		const page = chatComposerSessionFixture("claude").page!;
		const startTurn = vi
			.fn<DureAgentConversationClient["startTurn"]>()
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					"agent_conversation_conflict",
					"agent_conversation_conflict",
					{ kind: "operation", disposition: "stale_generation" },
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
		const message = (text: string) =>
			sendAgentChatMessage({
				agentId: "agent-1",
				profile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				},
				text,
			});

		await expect(message("first")).rejects.toMatchObject({
			code: "agent_conversation_conflict",
		});
		await expect(message("reviewed")).resolves.toEqual({ delivery: "sent" });
		expect(startTurn.mock.calls.map(([request]) => request.input)).toEqual([
			"first",
			"reviewed",
		]);
		expect([...(fixture.stored?.values() ?? [])]).toEqual([retained]);
	});
});
