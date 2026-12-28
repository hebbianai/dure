import { beforeEach, describe, expect, it } from "vitest";
import {
	convergeAgentChatDelta,
	convergeAgentChatHistory,
	projectAgentChatTranscript,
	transcriptTailFacts,
} from "@/lib/agents/chat/agentChatProjection";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationTypes";
import {
	isDeliveryConfirmedRow,
	joinUnconfirmedDeliveries,
	reconcileSettledDeliveryRow,
	settleConfirmedDeliveries,
} from "@/lib/agents/chat/unconfirmedDelivery";

type Body = AgentTimelineRowV1["item"]["body"];

let sequence = 0;
beforeEach(() => {
	sequence = 0;
});

function row(body: Body, clientMessageId: string | null): AgentTimelineRowV1 {
	sequence += 1;
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: "turn-1",
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

const started = () =>
	row({ type: "lifecycle", state: "turn_started", detail: null }, "first");
const completed = () =>
	row({ type: "lifecycle", state: "turn_completed", detail: null }, "first");
const said = (markdown: string, id: string) =>
	row({ type: "message", role: "user", markdown }, id);
const answered = (markdown: string) =>
	row({ type: "message", role: "assistant", markdown }, null);
const failedWith = (code: string, id: string | null) =>
	row({ type: "error", code, message: "Message delivery could not be confirmed." }, id);
const unconfirmed = (id: string | null) =>
	failedWith("agent_conversation_turn_unconfirmed", id);

/** Each block's rows in order: a message as its words, any other row as its
 * kind, and a row the line stands under says so. */
function shown(
	rows: AgentTimelineRowV1[],
	place?: { kind: "cloud" },
): string[][] {
	const { blocks, under } = joinUnconfirmedDeliveries(
		projectAgentChatTranscript(rows),
		place,
	);
	return blocks.map((block) =>
		(block.kind === "turn" ? block.rows : [block.row]).map(
			({ key, timeline }) => {
				const { body } = timeline.item;
				const words = body.type === "message" ? body.markdown : body.type;
				return under.has(key) ? `${words} (unconfirmed)` : words;
			},
		),
	);
}

describe("Dure's word that a message's delivery could not be confirmed", () => {
	it("shows under its message, whatever of the turn came between", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				answered("On it."),
				unconfirmed("second"),
				completed(),
			]),
		).toEqual([["fix the build", "and run clippy (unconfirmed)", "On it."]]);
	});

	it("shows there too when it became known after the turn ended", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				answered("Done."),
				completed(),
				unconfirmed("second"),
			]),
		).toEqual([["fix the build", "and run clippy (unconfirmed)", "Done."]]);
	});

	it("shows under a message that stands in no turn", () => {
		sequence = 10;
		const alone = (body: Body, id: string): AgentTimelineRowV1 => ({
			...row(body, id),
			item: { ...row(body, id).item, turnId: null },
		});
		expect(
			shown([
				alone({ type: "message", role: "user", markdown: "run clippy" }, "waited"),
				alone(
					{
						type: "error",
						code: "agent_conversation_turn_unconfirmed",
						message: "Codex Cloud did not confirm the turn.",
					},
					"waited",
				),
			]),
		).toEqual([["run clippy (unconfirmed)"]]);
	});

	it("marks each message it names and no other", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				said("then the docs", "third"),
				unconfirmed("second"),
				unconfirmed("third"),
			]),
		).toEqual([
			[
				"fix the build",
				"and run clippy (unconfirmed)",
				"then the docs (unconfirmed)",
			],
		]);
	});

	it("says so alone where the page does not hold its message, or holds it as a notice", () => {
		expect(shown([answered("Done."), unconfirmed("second")])).toEqual([
			["Done."],
			["error (unconfirmed)"],
		]);
		const notice = row(
			{
				type: "notice",
				notice: {
					kind: "remote_message",
					sender: { label: "build agent" },
					revision: "1",
				},
				markdown: "A message from build agent waits in your inbox.",
			},
			"told",
		);
		const told = shown([notice, unconfirmed("told")]).flat();
		expect(told).toContain("error (unconfirmed)");
		expect(told.filter((words) => words.endsWith("(unconfirmed)"))).toHaveLength(1);
	});

	it("leaves a row that names no message, and every other error, as they are", () => {
		expect(
			shown([
				started(),
				said("fix the build", "first"),
				said("and run clippy", "second"),
				unconfirmed(null),
				failedWith("provider_error", "second"),
			]),
		).toEqual([["fix the build", "and run clippy", "error", "error"]]);
	});

	it("leaves a cloud's conversation as its backend wrote it", () => {
		expect(
			shown(
				[
					started(),
					said("fix the build", "first"),
					said("and run clippy", "second"),
					unconfirmed("second"),
				],
				{ kind: "cloud" },
			),
		).toEqual([["fix the build", "and run clippy", "error"]]);
	});

	it("changes neither which message is the newest nor any row's key", () => {
		const rows = [
			started(),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			answered("On it."),
			unconfirmed("second"),
		];
		const before = projectAgentChatTranscript(rows);
		const after = joinUnconfirmedDeliveries(before).blocks;
		expect(transcriptTailFacts(after).lastUserKey).toBe(
			transcriptTailFacts(before).lastUserKey,
		);
		const keys = (blocks: typeof before) =>
			blocks.flatMap((block) =>
				(block.kind === "turn" ? block.rows : [block.row]).map(({ key }) => key),
			);
		expect(keys(after)).toEqual(keys(before).slice(0, -1));
		// A page the word is not in comes back as it was given.
		const plain = projectAgentChatTranscript(rows.slice(0, 4));
		expect(joinUnconfirmedDeliveries(plain).blocks).toBe(plain);
	});

	it("settles the end the backend gave a start nobody answered, and no other failure (#4817)", () => {
		const failed = (id: string) =>
			row({ type: "lifecycle", state: "turn_failed", detail: "provider_error" }, id);
		const confirmed = row(
			{ type: "provider_evidence", namespace: "dure.delivery", kind: "confirmed", value: {} },
			"first",
		);
		confirmed.cursor.sequence = 20;
		const kinds = (rows: AgentTimelineRowV1[]) =>
			settleConfirmedDeliveries(rows, [confirmed]).map(({ item: { body } }) =>
				body.type === "provider_evidence" ? body.kind : body.type,
			);
		const lost = [started(), said("fix the build", "first"), unconfirmed("first"), failed("first")];
		expect(kinds(lost)).toEqual(["lifecycle", "message", "confirmed", "confirmed"]);
		// It went on and then failed: that end is real.
		const later = [unconfirmed("first"), answered("On it."), failed("first")];
		expect(kinds(later)).toEqual(["confirmed", "message", "lifecycle"]);
		expect(kinds([unconfirmed("first"), failed("second")])).toEqual(["confirmed", "lifecycle"]);

		// An older page read before the event joins the settled one.
		const settled = settleConfirmedDeliveries(lost, [confirmed]);
		const equal = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
		expect(reconcileSettledDeliveryRow(settled[3]!, lost[3]!, equal)).toBe(settled[3]);
		expect(reconcileSettledDeliveryRow(lost[3]!, settled[3]!, equal)).toBe(settled[3]);
	});

	it("settles that end also where the page began with it when the event came (#4817)", () => {
		const pageOf = (rows: AgentTimelineRowV1[], final = rows[rows.length - 1]!.cursor.sequence) =>
			({
				binding: {
					interactionSessionId: "interaction-1",
					agentId: "agent-1",
					providerId: "codex",
					executionProfile: { kind: "provider_default" },
					providerConversationRef: null,
					runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
					timelineEpoch: "timeline-1",
					bindingRevision: 1,
				},
				rows,
				liveText: [],
				pendingRequests: [],
				activeTurn: null,
				latestFailure: null,
				recovery: null,
				goal: null,
				finalCursor: { epoch: "timeline-1", sequence: final },
				hasMore: false,
			}) as unknown as AgentTimelinePageV1;
		const expected = { agentId: "agent-1", interactionSessionId: "interaction-1" };
		const evidence: Body = { type: "provider_evidence", namespace: "dure.delivery", kind: "confirmed", value: {} };
		const [begun, message, word, end] = [
			started(),
			said("fix the build", "first"),
			unconfirmed("first"),
			row({ type: "lifecycle", state: "turn_failed", detail: "provider_error" }, "first"),
		];
		const delta = pageOf([row(evidence, "first"), started()]);
		// Only a new read knows whose end that is.
		expect(() => convergeAgentChatDelta(pageOf([end]), delta, expected)).toThrow("agent_chat_timeline_reset_required");
		// Another message's end needs none.
		const other = { ...end, item: { ...end.item, clientMessageId: "second" } };
		expect(convergeAgentChatDelta(pageOf([other]), delta, expected).rows[0]).toBe(other);
		// The rows above were read once the store had settled them, before the
		// event reached this page.
		const older = pageOf([begun, message, { ...word, item: { ...word.item, body: evidence } }], 1);
		const whole = convergeAgentChatHistory(pageOf([end]), pageOf([end]), older, expected);
		const settled = convergeAgentChatDelta(whole, delta, expected).rows.map(({ item: { body } }) =>
			body.type === "lifecycle" ? body.state : body.type === "provider_evidence" ? body.kind : body.type,
		);
		expect(settled).toEqual(["turn_started", "message", "confirmed", "confirmed", "confirmed", "turn_started"]);
	});

	it("clears the unconfirmed line and waiting fallback when a live delta confirms delivery", () => {
		const initialRows = [
			started(),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			unconfirmed("second"),
			row({ type: "queued_input", state: "dispatched" }, "fourth-queued"),
			row({ type: "queued_input", state: "queued" }, "third-queued"),
		];
		expect(shown(initialRows)).toEqual([
			["fix the build", "and run clippy (unconfirmed)"],
		]);

		// Fast path: a delta with no confirmation returns the exact same array.
		const plainDelta = [answered("Working on it.")];
		expect(settleConfirmedDeliveries(initialRows, plainDelta)).toBe(
			initialRows,
		);

		const confirmedSecond = row(
			{
				type: "provider_evidence",
				namespace: "dure.delivery",
				kind: "confirmed",
				value: { acceptedEventSequence: 5, tookBackFallback: false },
			},
			"second",
		);
		const confirmedThird = row(
			{
				type: "provider_evidence",
				namespace: "dure.delivery",
				kind: "confirmed",
				value: { acceptedEventSequence: 6, tookBackFallback: true },
			},
			"third",
		);
		const confirmedFourth = row(
			{
				type: "provider_evidence",
				namespace: "dure.delivery",
				kind: "confirmed",
				value: { acceptedEventSequence: 7, tookBackFallback: false },
			},
			"fourth",
		);
		expect(isDeliveryConfirmedRow(confirmedSecond)).toBe(true);

		const makePage = (rows: AgentTimelineRowV1[]): AgentTimelinePageV1 => ({
			binding: {
				schemaVersion: 1,
				interactionSessionId: "session-1",
				agentId: "agent-1",
				providerId: "claude",
				executionProfile: { kind: "provider_default" },
				providerConversationRef: null,
				runtime: {
					runtimeGeneration: "gen-1",
					providerEpoch: "epoch-1",
				},
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
			rows,
			liveText: [],
			pendingRequests: [],
			activeTurn: null,
			latestFailure: null,
			recovery: null,
			goal: null,
			finalCursor: rows[rows.length - 1]!.cursor,
			hasMore: false,
		});

		const initialPage = makePage(initialRows);
		const converged = convergeAgentChatDelta(
			initialPage,
			makePage([confirmedSecond, confirmedThird, confirmedFourth]),
			{ agentId: "agent-1", interactionSessionId: "session-1" },
		);
		// Cursors and item IDs of earlier rows stay intact.
		expect(converged.rows.slice(0, initialRows.length).map((r) => r.cursor)).toEqual(
			initialRows.map((r) => r.cursor),
		);
		expect(converged.rows[3]?.item.body).toEqual({
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { clientMessageId: "second" },
		});
		// Already-dispatched fallback stays untouched when tookBackFallback is false.
		expect(converged.rows[4]?.item.body).toEqual({
			type: "queued_input",
			state: "dispatched",
		});
		// Waiting fallback is rewritten when tookBackFallback is true.
		expect(converged.rows[5]?.item.body).toEqual({
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { queuedClientMessageId: "third-queued" },
		});
		// The unconfirmed line is gone immediately after delta convergence.
		expect(shown(converged.rows)).toEqual([
			["fix the build", "and run clippy"],
		]);

		// Overlapping loadOlder reconciles unsettled requested/older rows with
		// settled current rows without throwing agent_chat_history_row_conflict.
		const olderMessage: AgentTimelineRowV1 = {
			cursor: { epoch: "timeline-1", sequence: 0 },
			item: {
				itemId: "item-0",
				turnId: "turn-0",
				clientMessageId: "second",
				providerMessageId: null,
				body: {
					type: "error",
					code: "agent_conversation_turn_unconfirmed",
					message: "Message delivery could not be confirmed.",
				},
				createdAtMs: 0,
			},
		};
		const merged = convergeAgentChatHistory(
			converged,
			initialPage,
			makePage([olderMessage]),
			{ agentId: "agent-1", interactionSessionId: "session-1" },
		);
		expect(merged.rows[0]?.item.body).toEqual({
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { clientMessageId: "second" },
		});
		expect(merged.rows[4]?.item.body).toEqual({
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { clientMessageId: "second" },
		});

		// A post-confirmation cut-turn requeue at a higher sequence survives
		// convergeAgentChatHistory untouched (only pre-confirmation rows settle).
		const postCutRequeue = row(
			{ type: "queued_input", state: "queued" },
			"third-queued",
		);
		const withPostCut = convergeAgentChatDelta(
			converged,
			makePage([postCutRequeue]),
			{ agentId: "agent-1", interactionSessionId: "session-1" },
		);
		const mergedWithPostCut = convergeAgentChatHistory(
			withPostCut,
			initialPage,
			makePage([olderMessage]),
			{ agentId: "agent-1", interactionSessionId: "session-1" },
		);
		expect(
			mergedWithPostCut.rows.find(
				(r) => r.cursor.sequence === postCutRequeue.cursor.sequence,
			)?.item.body,
		).toEqual({ type: "queued_input", state: "queued" });

		// A retained refused_steer notice triggers a fresh Tail reset when its
		// fallback is taken back so the original notice markdown is restored.
		const refusedNotice = row(
			{
				type: "provider_evidence",
				namespace: "dure.delivery",
				kind: "refused_steer",
				value: { queuedClientMessageId: "notice-1-queued" },
			},
			"notice-1",
		);
		const confirmedNotice = row(
			{
				type: "provider_evidence",
				namespace: "dure.delivery",
				kind: "confirmed",
				value: { acceptedEventSequence: 9, tookBackFallback: true },
			},
			"notice-1",
		);
		expect(() =>
			convergeAgentChatDelta(
				makePage([refusedNotice]),
				makePage([confirmedNotice]),
				{ agentId: "agent-1", interactionSessionId: "session-1" },
			),
		).toThrow("agent_chat_timeline_reset_required");
	});
});
