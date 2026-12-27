import { describe, expect, it, vi } from "vitest";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	answerCloudQuestion,
	canAnswerCloudQuestion,
	openCloudQuestion,
} from "@/lib/agents/chat/cloudQuestion";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

const WAITING: AgentTimelineItemBodyV1 = {
	type: "provider_evidence",
	namespace: "dure",
	kind: "cloud_changes_waiting",
	value: { branch: "codex/dure-1", repository: "public", name: "sample/repo" },
};
const lifecycle = (state: "turn_started" | "turn_completed"): AgentTimelineItemBodyV1 => ({
	type: "lifecycle",
	state,
	detail: null,
});

function left(
	patch: Partial<AgentChatSessionView> = {},
	bodies: AgentTimelineItemBodyV1[] = [lifecycle("turn_started"), WAITING, lifecycle("turn_completed")],
): AgentChatSessionView {
	const session = chatComposerSessionFixture("codex");
	return {
		...session,
		page: {
			...session.page!,
			rows: bodies.map((body, at) => ({
				cursor: { epoch: "timeline-1", sequence: at + 1 },
				item: {
					itemId: `item-${at}`,
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					createdAtMs: at,
					body,
				},
			})),
		},
		...patch,
	};
}

function port(session: AgentChatSessionView, send = vi.fn(async () => {})) {
	const state = { ...session };
	const value = {
		snapshot: () => state,
		update: (patch: object) => void Object.assign(state, patch),
		send,
	} as unknown as AgentChatSessionPort;
	return { state, send, value };
}

describe("the question about changes left in the cloud", () => {
	it("stands on the newest turn alone, while nothing else runs or waits", () => {
		expect(openCloudQuestion(left())).toEqual({
			itemId: "item-1",
			waiting: {
				branch: "codex/dure-1",
				repository: "sample/repo",
				copy: "agents.chat.cloudQuestion.public",
			},
		});
		const later: AgentTimelineItemBodyV1[] = [
			lifecycle("turn_started"),
			{ type: "message", role: "user", markdown: "And the docs?" },
		];
		for (const next of later) expect(openCloudQuestion(left({}, [WAITING, next]))).toBeUndefined();
		for (const busy of [
			{ activeTurn: { turnId: "turn-2", clientMessageId: "message-2" } },
			{ queuedMessages: [{ clientMessageId: "q", preview: "q", sequence: 1 }] },
			{ answeredCloudQuestion: "item-1" },
		])
			expect(openCloudQuestion(left(busy))).toBeUndefined();
		// An answer to an earlier one says nothing about this one.
		expect(openCloudQuestion(left({ answeredCloudQuestion: "item-0" }))).toBeDefined();
	});

	it("takes a yes only while a message could be sent", () => {
		expect(canAnswerCloudQuestion(left())).toBe(true);
		expect(canAnswerCloudQuestion(left(), true)).toBe(false);
		for (const closed of [{ sending: true }, { reconnecting: true }, { retryTurnAvailable: true }])
			expect(canAnswerCloudQuestion(left(closed))).toBe(false);
	});

	it("sends a yes once, and nothing for Not now", async () => {
		const yes = port(left());
		await Promise.all([
			answerCloudQuestion(yes.value, "Push your changes."),
			answerCloudQuestion(yes.value, "Push your changes."),
		]);
		expect(yes.send).toHaveBeenCalledOnce();
		expect(yes.send).toHaveBeenCalledWith("Push your changes.", expect.any(Function));

		const notNow = port(left({ sending: true }));
		await answerCloudQuestion(notNow.value);
		expect(notNow.send).not.toHaveBeenCalled();
		expect(openCloudQuestion(notNow.state)).toBeUndefined();
	});

	it("asks again, with the reason, when the yes was not sent", async () => {
		const send = vi.fn(async (input: string, restore: (input: string, error: Error) => void) =>
			restore(input, new Error("Refused")),
		);
		const failed = port(left(), send as never);
		await answerCloudQuestion(failed.value, "Push your changes.");
		expect(openCloudQuestion(failed.state)?.itemId).toBe("item-1");
		expect(failed.state.actionError).toBe("Refused");
	});
});
