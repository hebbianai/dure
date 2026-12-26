import { describe, expect, it, vi } from "vitest";
import {
	type AgentChatSessionPort,
	currentProviderExit,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	canResendFailedTurn,
	resendFailedTurn,
} from "@/lib/agents/chat/failedTurnResend";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { cutNoticeWith, cutNoticeWithAll } from "@/test/cutNoticeFixture";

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

	it("allows it once the provider exited, for the backend to start it again", () => {
		const ended = failed();
		ended.page!.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 9 },
				item: {
					itemId: "exit-1",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					createdAtMs: 9,
					body: { type: "lifecycle", state: "session_exited", detail: null },
				},
			},
		];
		expect(currentProviderExit(ended)?.itemId).toBe("exit-1");
		expect(canResendFailedTurn(ended)).toBe(true);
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

describe("resendFailedTurn", () => {
	const sentBy = async (userInput: string) => {
		const send = vi.fn(async () => {});
		const settled = failed({}, userInput);
		const snapshot = { ...settled, page: { ...settled.page!, liveText: [] } };
		await resendFailedTurn({
			snapshot: () => snapshot,
			update: () => {},
			send,
		} as unknown as AgentChatSessionPort);
		return send.mock.calls.map(([input]: unknown[]) => input);
	};

	it("sends the message the store kept", async () => {
		expect(await sentBy("finish the report")).toEqual(["finish the report"]);
	});

	it("sends the person's own words where Dure had given them again inside its notice of a cut turn", async () => {
		expect(await sentBy(cutNoticeWith("finish the report"))).toEqual([
			"finish the report",
		]);
	});

	it("sends nothing where that notice had given more than one message: they were sent apart", async () => {
		const notice = cutNoticeWithAll(["finish the report", "and send it"]);
		expect(canResendFailedTurn(failed({}, notice))).toBe(false);
		expect(await sentBy(notice)).toEqual([]);
	});
});
