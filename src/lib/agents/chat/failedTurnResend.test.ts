import { describe, expect, it } from "vitest";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { canResendFailedTurn } from "@/lib/agents/chat/failedTurnResend";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

function failed(
	patch: Partial<AgentChatSessionView> = {},
	userInput: string | null = "finish the report",
): AgentChatSessionView {
	const session = chatComposerSessionFixture("claude");
	return {
		...session,
		page: {
			...session.page!,
			latestFailure: {
				itemId: "failure-1",
				createdAtMs: 2,
				reason: "provider_error",
				userInput,
			},
		},
		...patch,
	};
}

describe("canResendFailedTurn", () => {
	it("allows it for the latest failure of an idle session", () => {
		expect(canResendFailedTurn(failed())).toBe(true);
		expect(canResendFailedTurn(chatComposerSessionFixture("claude"))).toBe(
			false,
		);
	});

	it("allows it once per failure", () => {
		expect(
			canResendFailedTurn(failed({ resentFailureItemId: "failure-1" })),
		).toBe(false);
		// A later failure is a new one.
		expect(
			canResendFailedTurn(failed({ resentFailureItemId: "failure-0" })),
		).toBe(true);
	});

	it("needs the message the store kept", () => {
		expect(canResendFailedTurn(failed({}, null))).toBe(false);
		expect(canResendFailedTurn(failed({}, "  "))).toBe(false);
	});

	it("waits for whatever else the conversation is doing", () => {
		const busy: Partial<AgentChatSessionView>[] = [
			{ activeTurn: { turnId: "turn-2", clientMessageId: "message-2" } },
			{ queuedMessages: [{ clientMessageId: "q", preview: "q", sequence: 1 }] },
			{ sending: true },
			{ retryTurnAvailable: true },
			{ reconnecting: true },
			{ phase: "connecting" },
		];
		for (const patch of busy)
			expect(canResendFailedTurn(failed(patch)), JSON.stringify(patch)).toBe(
				false,
			);
		expect(canResendFailedTurn(failed(), true)).toBe(false);
	});
});
