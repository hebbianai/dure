import { describe, expect, it, vi } from "vitest";
import {
	type AgentChatSessionPort,
	currentProviderExit,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	canResendFailedTurn,
	canSendUnconfirmedAgain,
	resendFailedTurn,
	sendUnconfirmedAgain,
	unconfirmedMessage,
} from "@/lib/agents/chat/failedTurnResend";
import { formatDureSendHeader } from "@/lib/agents/dureSendHeader";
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

describe("a message whose delivery could not be confirmed", () => {
	const idle = () => chatComposerSessionFixture("claude");
	const fromAgent = `${formatDureSendHeader({ agentName: "build agent" })} and run clippy`;

	it("is sent again as the person wrote it", () => {
		expect(unconfirmedMessage("and run clippy")).toBe("and run clippy");
		expect(unconfirmedMessage(cutNoticeWith("and run clippy"))).toBe(
			"and run clippy",
		);
	});

	it("is not the person's to send again when another agent sent it, when one notice gave several, or when it holds no words", () => {
		expect(unconfirmedMessage(fromAgent)).toBeUndefined();
		expect(
			unconfirmedMessage(cutNoticeWithAll(["and run clippy", "then the docs"])),
		).toBeUndefined();
		expect(unconfirmedMessage("  ")).toBeUndefined();
	});

	it("can be sent while the composer's own Send would be open, also while a turn runs", () => {
		expect(canSendUnconfirmedAgain(idle())).toBe(true);
		expect(
			canSendUnconfirmedAgain({
				...idle(),
				activeTurn: { turnId: "turn-2", clientMessageId: "message-2" },
			}),
		).toBe(true);
	});

	it("waits while a message waits or is on its way", () => {
		const busy: Partial<AgentChatSessionView>[] = [
			{ queuedMessages: [{ clientMessageId: "q", preview: "q", sequence: 1 }] },
			{ sending: true },
			{ retryTurnAvailable: true },
			{ reconnecting: true },
			{ phase: "connecting" },
		];
		for (const patch of busy)
			expect(
				canSendUnconfirmedAgain({ ...idle(), ...patch }),
				JSON.stringify(patch),
			).toBe(false);
		expect(canSendUnconfirmedAgain(idle(), true)).toBe(false);
	});

	const sentBy = async (
		markdown: string,
		patch: Partial<AgentChatSessionView> = {},
	) => {
		const send = vi.fn(async () => {});
		const snapshot = { ...idle(), ...patch };
		await sendUnconfirmedAgain(
			{
				snapshot: () => snapshot,
				update: () => {},
				send,
			} as unknown as AgentChatSessionPort,
			markdown,
		);
		return send.mock.calls.map(([input]: unknown[]) => input);
	};

	it("goes as a new message through the composer's send", async () => {
		expect(await sentBy("and run clippy")).toEqual(["and run clippy"]);
	});

	it("sends nothing that is not the person's to send, and nothing while the session cannot send", async () => {
		expect(await sentBy(fromAgent)).toEqual([]);
		expect(await sentBy("and run clippy", { sending: true })).toEqual([]);
	});

	it("says why above the composer when nothing was sent", async () => {
		const update = vi.fn();
		const snapshot = idle();
		await sendUnconfirmedAgain(
			{
				snapshot: () => snapshot,
				update,
				send: async (
					input: string,
					restore: (input: string, error: unknown) => void,
				) => restore(input, new Error("backend unreachable")),
			} as unknown as AgentChatSessionPort,
			"and run clippy",
		);
		expect(update).toHaveBeenCalledWith({ actionError: "backend unreachable" });
	});
});
