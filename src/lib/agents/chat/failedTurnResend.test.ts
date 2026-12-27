import { describe, expect, it, vi } from "vitest";
import {
	type AgentChatSessionPort,
	currentProviderExit,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	canGoOnFromFailedTurn,
	canResendFailedTurn,
	resendFailedTurn,
	sendUnconfirmedAgain,
	unconfirmedToSendAgain,
} from "@/lib/agents/chat/failedTurnResend";
import { formatDureSendHeader } from "@/lib/agents/dureSendHeader";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { cutNoticeWith, cutNoticeWithAll } from "@/test/cutNoticeFixture";
import workMessages from "../../../../crates/dure-app/testdata/work-message-v1.json";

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

describe("going on from a failed turn (#4550)", () => {
	it("needs no kept message, and goes once per failure", () => {
		expect(canGoOnFromFailedTurn(failed({}, null))).toBe(true);
		expect(canGoOnFromFailedTurn(failed({ resentFailureItemId: "failure-1" }))).toBe(false);
		expect(canGoOnFromFailedTurn(failed({ sending: true }))).toBe(false);
		expect(canGoOnFromFailedTurn(failed(), true)).toBe(false);
	});

	it("is no way on from a conversation too long for its model", () => {
		const full = failed();
		full.page!.latestFailure = { ...full.page!.latestFailure!, reason: "context_window_exceeded" };
		expect(canGoOnFromFailedTurn(full)).toBe(false);
	});

	it("is left out for a cloud's failure, which says what to do there", () => {
		const cloud = failed();
		cloud.page!.place = { kind: "cloud" };
		expect(canGoOnFromFailedTurn(cloud)).toBe(false);
	});

	it("sends its words also after an answer the failure cut off, and marks the failure answered", async () => {
		const send = vi.fn(async () => {});
		const update = vi.fn();
		const settled = failed({}, null);
		const snapshot = { ...settled, page: { ...settled.page!, liveText: [{}] } };
		await resendFailedTurn(
			{ snapshot: () => snapshot, update, send } as unknown as AgentChatSessionPort,
			"Go on.",
		);
		expect(send.mock.calls.map(([input]: unknown[]) => input)).toEqual(["Go on."]);
		expect(update).toHaveBeenCalledWith({ resentFailureItemId: "failure-1" });
	});
});

describe("a message whose delivery could not be confirmed", () => {
	type Row = AgentTimelineRowV1;
	const row = (
		body: Row["item"]["body"],
		clientMessageId: string | null,
	): Row => ({
		cursor: { epoch: "timeline-1", sequence: 1 },
		item: {
			itemId: `item-${clientMessageId}-${body.type}`,
			turnId: "turn-1",
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: 1,
		},
	});
	const said = (markdown: string, id: string) =>
		row({ type: "message", role: "user", markdown }, id);
	const unconfirmed = (id: string) =>
		row(
			{
				type: "error",
				code: "agent_conversation_turn_unconfirmed",
				message: "Message delivery could not be confirmed.",
			},
			id,
		);
	const answered = row(
		{ type: "message", role: "assistant", markdown: "On it." },
		null,
	);
	/** An idle session whose page holds `rows`. */
	const holding = (
		rows: Row[],
		patch: Partial<AgentChatSessionView> = {},
		place?: { kind: "cloud" },
	): AgentChatSessionView => {
		const session = chatComposerSessionFixture("claude");
		return {
			...session,
			...patch,
			page: { ...session.page!, rows, ...(place ? { place } : {}) },
		};
	};
	const joined = (markdown = "and run clippy") => [
		said("fix the build", "first"),
		said(markdown, "second"),
		answered,
		unconfirmed("second"),
	];
	const again = { clientMessageId: "second", message: "and run clippy" };
	const fromAgent = `${formatDureSendHeader({ agentName: "build agent" })} and run clippy`;

	it("can be sent again as the person wrote it, while it is the newest message", () => {
		expect(unconfirmedToSendAgain(holding(joined()))).toEqual(again);
		const files = buildPromptWithAttachments("and run clippy", ["/tmp/log.txt"]);
		expect(unconfirmedToSendAgain(holding(joined(files)))?.message).toBe(files);
		expect(
			unconfirmedToSendAgain(
				holding([...joined(), said("did you run clippy?", "third")]),
			),
		).toBeUndefined();
		expect(
			unconfirmedToSendAgain(
				holding([said("fix the build", "first"), unconfirmed("gone")]),
			),
		).toBeUndefined();
	});

	it("is not the person's to send again when another agent sent it, when it is a provider command, when it was written in Work, when one notice gave several, or when it holds no words", () => {
		const notTheirs = [
			fromAgent,
			"/compact",
			workMessages.messages[0]!.prompt,
			cutNoticeWithAll(["and run clippy", "then the docs"]),
			"  ",
		];
		for (const markdown of notTheirs)
			expect(
				unconfirmedToSendAgain(holding(joined(markdown))),
				markdown.slice(0, 40),
			).toBeUndefined();
	});

	it("is not offered before a gap in the page, where the provider's own history can show a newer message", () => {
		const gap = row(
			{
				type: "history_boundary",
				reason: "provider_history",
				requestedAfterProviderSequence: 1,
				droppedThroughProviderSequence: 2,
			},
			null,
		);
		expect(unconfirmedToSendAgain(holding([...joined(), gap]))).toBeUndefined();
	});

	it("is not sent as new in a cloud: its cloud may hold what the conversation does not show", () => {
		expect(
			unconfirmedToSendAgain(holding(joined(), {}, { kind: "cloud" })),
		).toBeUndefined();
	});

	it("can be sent while the composer's own Send would be open, also while a turn runs", () => {
		expect(
			unconfirmedToSendAgain(
				holding(joined(), {
					activeTurn: { turnId: "turn-2", clientMessageId: "message-2" },
				}),
			),
		).toEqual(again);
	});

	it("waits while a message waits or is on its way, and is offered once", () => {
		const busy: Partial<AgentChatSessionView>[] = [
			{ queuedMessages: [{ clientMessageId: "q", preview: "q", sequence: 1 }] },
			{ sending: true },
			{ retryTurnAvailable: true },
			{ reconnecting: true },
			{ phase: "connecting" },
			{ sentAgainMessageId: "second" },
		];
		for (const patch of busy)
			expect(
				unconfirmedToSendAgain(holding(joined(), patch)),
				JSON.stringify(patch),
			).toBeUndefined();
		expect(unconfirmedToSendAgain(holding(joined()), true)).toBeUndefined();
	});

	/** A session port over one snapshot, whose send answers as `answer` says. */
	const port = (
		rows: Row[] = joined(),
		answer: "sent" | "nothing sent" = "sent",
	) => {
		let snapshot = holding(rows);
		const sent: string[] = [];
		const session = {
			snapshot: () => snapshot,
			update: (next: Partial<AgentChatSessionView>) => {
				snapshot = { ...snapshot, ...next };
			},
			send: async (
				input: string,
				restore: (input: string, error: unknown) => void,
			) => {
				if (answer === "sent") sent.push(input);
				else restore(input, new Error("backend unreachable"));
			},
		} as unknown as AgentChatSessionPort;
		return { session, sent, snapshot: () => snapshot };
	};

	it("goes as a new message through the composer's send", async () => {
		const { session, sent } = port();
		await sendUnconfirmedAgain(session, "second");
		expect(sent).toEqual(["and run clippy"]);
	});

	it("sends nothing for a press under another message than the one the session offers", async () => {
		const { session, sent, snapshot } = port();
		await sendUnconfirmedAgain(session, "first");
		expect(sent).toEqual([]);
		expect(snapshot().sentAgainMessageId).toBeUndefined();
	});

	it("goes once: a second press sends nothing, also before a read shows the new message", async () => {
		const { session, sent, snapshot } = port();
		await sendUnconfirmedAgain(session, "second");
		await sendUnconfirmedAgain(session, "second");
		expect(sent).toEqual(["and run clippy"]);
		expect(snapshot().sentAgainMessageId).toBe("second");
	});

	it("sends nothing where the page offers nothing: the press reads the session, not the view", async () => {
		const { session, sent, snapshot } = port(joined(fromAgent));
		await sendUnconfirmedAgain(session, "second");
		expect(sent).toEqual([]);
		expect(snapshot().sentAgainMessageId).toBeUndefined();
	});

	it("says why above the composer when nothing was sent, and offers it again", async () => {
		const { session, snapshot } = port(joined(), "nothing sent");
		await sendUnconfirmedAgain(session, "second");
		expect(snapshot().actionError).toBe("backend unreachable");
		expect(snapshot().sentAgainMessageId).toBeUndefined();
		expect(unconfirmedToSendAgain(snapshot())).toEqual(again);
	});
});
