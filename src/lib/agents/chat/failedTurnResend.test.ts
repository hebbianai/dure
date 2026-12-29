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
	failedTurnHeldDeleted,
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

describe("a failed turn that held a deleted message (#5119)", () => {
	type Body = AgentTimelineRowV1["item"]["body"];
	/** A row's body, under its turn's first message or under `clientMessageId`. */
	type Held = Body | { body: Body; clientMessageId: string };
	const started: Body = { type: "lifecycle", state: "turn_started", detail: null };
	const words: Body = { type: "message", role: "user", markdown: "finish the report" };
	/** A message's own row as the backend gives it once its sender deleted
	 * it, or with no `was` the row that only tells of the delete. */
	const deleted = (was: Record<string, true> = { message: true }): Body => ({
		type: "provider_evidence",
		namespace: "dure.delivery",
		kind: "deleted",
		value: { clientMessageId: "second", ...was },
	});
	const overloaded: Body = {
		type: "provider_evidence",
		namespace: "provider.claude",
		kind: "turn_failure_cause",
		value: { error: "server_error", status: 529 },
	};
	/** An idle session whose first turn held `before` and ended, and whose
	 * second held `held` and failed, with the message the store kept. */
	const failing = (
		held: Held[],
		userInput: string | null = null,
		before: Held[] = [words],
		patch: Partial<AgentChatSessionView> = {},
	): AgentChatSessionView => {
		const turns: [string, Held[]][] = [
			["first", [started, ...before, { type: "lifecycle", state: "turn_completed", detail: null }]],
			["second", [started, ...held, { type: "lifecycle", state: "turn_failed", detail: "provider_error" }]],
		];
		const rows = turns
			.flatMap(([first, bodies]) =>
				bodies.map((held) => ({ turnId: `turn-${first}`, ...("body" in held ? held : { body: held, clientMessageId: first }) })),
			)
			.map(({ turnId, clientMessageId, body }, index): AgentTimelineRowV1 => ({
				cursor: { epoch: "timeline-1", sequence: index + 1 },
				item: { itemId: `item-${index + 1}`, turnId, clientMessageId, providerMessageId: null, body, createdAtMs: index + 1 },
			}));
		const session = chatComposerSessionFixture("claude");
		return {
			...session,
			page: {
				...session.page!,
				rows,
				latestFailure: { itemId: `item-${rows.length}`, createdAtMs: rows.length, reason: "provider_error", userInput },
			},
			...patch,
		};
	};

	it("names the turn's message where the store kept none of it to send again", () => {
		expect(failedTurnHeldDeleted(failing([deleted(), overloaded]))).toBe("second");
		// Also where the agent had begun: there is still nothing to send.
		const answer: Body = { type: "message", role: "assistant", markdown: "Starting." };
		expect(failedTurnHeldDeleted(failing([deleted(), answer, overloaded]))).toBe("second");
	});

	it("reads the turn's messages as the store does: by the message that began it, or by its turn", () => {
		// A message that joined the turn stands under its own ID.
		const joined = { body: deleted(), clientMessageId: "third" };
		expect(failedTurnHeldDeleted(failing([joined, overloaded]))).toBe("second");
		const session = failing([joined, overloaded]);
		const turnless = session.page!.rows.map((row) => ({ ...row, item: { ...row.item, turnId: null } }));
		expect(failedTurnHeldDeleted({ ...session, page: { ...session.page!, rows: turnless } })).toBeUndefined();
		// The end of the turn before can be told late, among this turn's rows.
		const late = failing([deleted(), overloaded]);
		const rows = [...late.page!.rows];
		const [ended] = rows.splice(2, 1);
		rows.splice(4, 0, ended!);
		expect(rows.map(({ item }) => item.body.type === "lifecycle" && item.body.state).filter(Boolean)).toEqual([
			"turn_started",
			"turn_started",
			"turn_completed",
			"turn_failed",
		]);
		expect(failedTurnHeldDeleted({ ...late, page: { ...late.page!, rows } })).toBe("second");
	});

	it("names none while a message of the turn stands, which is sent again", () => {
		expect(failedTurnHeldDeleted(failing([words, deleted(), overloaded], "finish the report"))).toBeUndefined();
		expect(canResendFailedTurn(failing([words, deleted(), overloaded], "finish the report"))).toBe(true);
	});

	it("names none for a failure that offers no second try anyway", () => {
		expect(failedTurnHeldDeleted(failing([deleted()]))).toBeUndefined();
	});

	it("names none for a delete that the failed turn's own rows don't show", () => {
		// The row that only tells of the delete stands where it happened.
		expect(failedTurnHeldDeleted(failing([deleted({}), overloaded]))).toBeUndefined();
		// A message of an earlier turn.
		expect(failedTurnHeldDeleted(failing([overloaded], null, [deleted()]))).toBeUndefined();
	});

	it("names none once the failure was answered, or while a message waits", () => {
		const held = [deleted(), overloaded];
		const failure = failing(held).page!.latestFailure!.itemId;
		expect(failedTurnHeldDeleted(failing(held, null, [words], { resentFailureItemId: failure }))).toBeUndefined();
		const waits = [{ clientMessageId: "third", sequence: 9, preview: "and the tests" }];
		expect(failedTurnHeldDeleted(failing(held, null, [words], { queuedMessages: waits }))).toBeUndefined();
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
	const fromAgent = `${formatDureSendHeader({ agentName: "build agent" })} and run clippy`;

	const offer = (session: AgentChatSessionView, held = false) =>
		unconfirmedToSendAgain(session, held).available.get("second");

	it("keeps the whole message, also before a newer one, and never borrows another's words", () => {
		expect(offer(holding(joined()))?.message).toBe("and run clippy");
		const files = buildPromptWithAttachments("and run clippy", ["/tmp/log.txt"]);
		expect(offer(holding(joined(files)))?.message).toBe(files);
		expect(offer(holding([...joined(), said("did you run clippy?", "third")]))?.message).toBe("and run clippy");
		expect(unconfirmedToSendAgain(holding([said("fix the build", "first"), unconfirmed("gone")])).available.size).toBe(0);
	});

	it("keeps the sender and files, leaving only the cut notice behind", () => {
		for (const words of [fromAgent, buildPromptWithAttachments("read", ["/tmp/log.txt"])])
			for (const markdown of [words, cutNoticeWith(words)])
				expect(offer(holding(joined(markdown)))?.message).toBe(words);
	});

	it("preserves Work's instructions and reply identity even after a cut or edit", () => {
		const message = workMessages.messages[0]!.prompt;
		// The text alone cannot tell Work where to return a reply.
		expect(offer(holding(joined(message)))).toBeUndefined();
		for (const id of ["team-mention-abc", "team-mention-abc-queued", "team-mention-abc-edited-1"]) {
			const rows = [said(id.endsWith("-queued") ? cutNoticeWith(message) : message, id), unconfirmed(id)];
			const next = unconfirmedToSendAgain(holding(rows)).available.get(id);
			expect(next?.message).toBe(message);
			expect(next?.clientMessageId).toMatch(/^team-mention-abc-edited-/);
		}
	});

	it("leaves out commands even inside notices, several messages together, and empty input", () => {
		for (const markdown of ["/compact", cutNoticeWith("/compact"), cutNoticeWithAll(["and run clippy", "then the docs"]), "  "])
			expect(offer(holding(joined(markdown))), markdown.slice(0, 40)).toBeUndefined();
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
		expect(offer(holding([...joined(), gap]))).toBeUndefined();
	});

	it("is not sent as new in a cloud: its cloud may hold what the conversation does not show", () => {
		expect(
			offer(holding(joined(), {}, { kind: "cloud" })),
		).toBeUndefined();
	});

	it("requires the composer's Send, also while a turn runs", () => {
		expect(offer(holding(joined(), { activeTurn: { turnId: "turn-2", clientMessageId: "message-2" } }))?.message).toBe("and run clippy");
		const busy: Partial<AgentChatSessionView>[] = [
			{ sending: true }, { retryTurnAvailable: true }, { reconnecting: true }, { phase: "connecting" },
		];
		for (const patch of busy)
			expect(offer(holding(joined(), patch)), JSON.stringify(patch)).toBeUndefined();
		expect(offer(holding(joined()), true)).toBeUndefined();
	});

	it("checks both IDs a copy can wait or stand under, and allows unrelated queued input", () => {
		const copy = offer(holding(joined()))!.clientMessageId;
		const waiting = (clientMessageId: string) => holding(joined(), {
			queuedMessages: [{ clientMessageId, preview: "short preview", sequence: 1 }],
		});
		for (const id of ["second-queued", copy, `${copy}-queued`]) {
			expect(offer(waiting(id))).toBeUndefined();
			expect(offer(holding([...joined(), said("and run clippy", id)]))).toBeUndefined();
		}
		expect(offer(waiting("q"))?.message).toBe("and run clippy");
	});

	it("waits for a complete queue and follows the newest state of a queued copy", () => {
		const copy = offer(holding(joined()))!.clientMessageId;
		const waiting = row({ type: "queued_input", state: "queued" }, copy);
		const canceled = row({ type: "queued_input", state: "canceled" }, copy);
		expect(offer(holding(joined(), { queuedMoreAfter: 8 }))).toBeUndefined();
		expect(offer(holding([...joined(), waiting]))).toBeUndefined();
		expect(offer(holding([...joined(), waiting, canceled]))?.message).toBe("and run clippy");
	});

	it("never sends another part of the same cut turn while a notice holding both waits or stands", () => {
		const notice = cutNoticeWithAll(["fix the build", "and run clippy"]);
		const cut = [
			row({ type: "lifecycle", state: "turn_started", detail: null }, "first"),
			...joined(),
			row({ type: "lifecycle", state: "turn_failed", detail: "runtime_replaced" }, "first"),
		];
		const queued = { clientMessageId: "first-queued", preview: notice.slice(0, 100), sequence: 8 };
		expect(offer(holding(cut, { queuedMessages: [queued] }))).toBeUndefined();
		expect(offer(holding([...cut, said(notice, "first-queued")]))).toBeUndefined();
		// A canceled queue row carries no words for the new send.
		const canceled = row({ type: "queued_input", state: "canceled", markdown: notice }, "first-queued");
		expect(offer(holding([...cut, canceled]))?.message).toBe("and run clippy");
	});

	it("never offers a message its sender deleted, also where the page still holds its words (#5097)", () => {
		const deleted = (id: string, was: Record<string, true> = {}) =>
			row(
				{
					type: "provider_evidence",
					namespace: "dure.delivery",
					kind: "deleted",
					value: { clientMessageId: id, ...was },
				},
				id,
			);
		// A phone keeps the rows it read before the delete. The row that says
		// so can also stand before the message, on an earlier page.
		for (const rows of [[...joined(), deleted("second")], [deleted("second"), ...joined()]]) {
			const { available, sent } = unconfirmedToSendAgain(holding(rows));
			expect(available.size).toBe(0);
			expect(sent.size).toBe(0);
		}
		// A copy that was deleted after a turn took it had been sent.
		const copy = offer(holding(joined()))!.clientMessageId;
		const again = unconfirmedToSendAgain(holding([...joined(), deleted(copy, { message: true })]));
		expect(again.available.size).toBe(0);
		expect([...again.sent]).toEqual(["second"]);
	});

	it("never offers the original after another device sent it following a provider refusal", () => {
		const copy = offer(holding(joined(), { refusedResends: new Map([["second", 1]]) }))!;
		expect(offer(holding([...joined(), said(copy.message, copy.clientMessageId)]))).toBeUndefined();
	});

	it("bounds repeated sends of even a maximum length ID and keeps each generation distinct", () => {
		let id = "a".repeat(160);
		const ids = new Set([id]);
		for (let n = 0; n < 12; n++) {
			const rows = [said("words", id), unconfirmed(id)];
			const next = unconfirmedToSendAgain(holding(rows)).available.get(id)!;
			expect(next.actionId).toMatch(/^[a-zA-Z0-9][a-zA-Z0-9._:-]{0,63}$/);
			expect(next.clientMessageId).toBe(`phone-message-${next.actionId}`);
			expect(next.turnId).toBe(`phone-turn-${next.actionId}`);
			expect(next.clientMessageId.length + "-queued".length).toBeLessThanOrEqual(160);
			id = next.clientMessageId;
			expect(ids.has(id)).toBe(false);
			ids.add(id);
		}
	});

	/** One stale read, and the backend's one receipt per ID. */
	const port = (rows: Row[] = joined()) => {
		let snapshot = holding(rows);
		const sent = new Map<string, string>();
		const send = vi.fn(async (input: string, _restore: (input: string, error: unknown) => void, ids: { clientMessageId: string }) => {
			const previous = sent.get(ids.clientMessageId);
			if (previous !== undefined) expect(input).toBe(previous);
			sent.set(ids.clientMessageId, input);
		});
		const session = {
			snapshot: () => snapshot,
			update: (next: Partial<AgentChatSessionView>) => {
				snapshot = { ...snapshot, ...next };
			},
			send,
		} as unknown as AgentChatSessionPort;
		return { session, send, sent, snapshot: () => snapshot };
	};

	it.each([[2, [1, 0]], [3, [2, 0, 1]]] as const)("sends %i messages independently and once each across repeated presses", async (count, order) => {
		const messages = ["first", fromAgent, "third"].slice(0, count);
		const rows = messages.flatMap((words, i) => [said(words, String(i)), unconfirmed(String(i))]);
		const { session, sent, send } = port(rows);
		for (const i of [...order, ...order]) await sendUnconfirmedAgain(session, String(i));
		expect([...sent.values()]).toEqual(order.map((i) => messages[i]));
		expect(send.mock.calls.slice(count).map((call) => call[2])).toEqual(send.mock.calls.slice(0, count).map((call) => call[2]));
	});

	it("checks the session at press time, including whether a copy has arrived", async () => {
		const copy = offer(holding(joined()))!.clientMessageId;
		for (const [rows, id] of [[joined(), "first"], [joined("/compact"), "second"], [[...joined(), said("and run clippy", copy)], "second"]] as const) {
			const { session, send } = port([...rows]);
			await sendUnconfirmedAgain(session, id);
			expect(send).not.toHaveBeenCalled();
		}
	});

	it("says why above the composer when nothing was sent, and sends on another press", async () => {
		const { session, snapshot, send, sent } = port();
		send.mockImplementationOnce(async (input, restore) => restore(input, new Error("backend unreachable")));
		await sendUnconfirmedAgain(session, "second");
		expect(snapshot().actionError).toBe("backend unreachable");
		expect(offer(snapshot())?.message).toBe("and run clippy");
		await sendUnconfirmedAgain(session, "second");
		expect([...sent.values()]).toEqual(["and run clippy"]);
	});
});
