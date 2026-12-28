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
import { isDeletedMessage } from "@/lib/agents/chat/deletedMessage";
import { joinUnconfirmedDeliveries } from "@/lib/agents/chat/unconfirmedDelivery";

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
			turnId: null,
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

const lifecycle = (state: string, id: string, detail: string | null = null) =>
	row({ type: "lifecycle", state, detail } as Body, id);
const said = (markdown: string, id: string) =>
	row({ type: "message", role: "user", markdown }, id);
const answered = (markdown: string) =>
	row({ type: "message", role: "assistant", markdown }, null);
const unconfirmed = (id: string) =>
	row(
		{
			type: "error",
			code: "agent_conversation_turn_unconfirmed",
			message: "Message delivery could not be confirmed.",
		},
		id,
	);
/** What the backend says of the message `id` once its sender deleted it: in
 * the place of the row that `was` there, or as the row that tells of the
 * delete. */
const deleted = (id: string, was?: "message" | "unconfirmed"): Body => ({
	type: "provider_evidence",
	namespace: "dure.delivery",
	kind: "deleted",
	value: was ? { clientMessageId: id, [was]: true } : { clientMessageId: id },
});
/** `read` as the backend gives that row after the delete. */
const gone = (
	read: AgentTimelineRowV1,
	was?: "message" | "unconfirmed",
): AgentTimelineRowV1 => ({
	...read,
	item: { ...read.item, body: deleted(read.item.clientMessageId ?? "", was) },
});

/** Each block's rows in order: a message as its words, a deleted one as
 * "(deleted)", any other row as its kind; a row the line that a delivery
 * could not be confirmed stands under says so. */
function shown(rows: AgentTimelineRowV1[]): string[][] {
	const { blocks, under } = joinUnconfirmedDeliveries(projectAgentChatTranscript(rows));
	return blocks.map((block) =>
		(block.kind === "turn" ? block.rows : [block.row]).map(({ key, timeline }) => {
			const { body } = timeline.item;
			const words = isDeletedMessage(body)
				? "(deleted)"
				: body.type === "message"
					? body.markdown
					: body.type;
			return under.has(key) ? `${words} (unconfirmed)` : words;
		}),
	);
}

const pageOf = (
	rows: AgentTimelineRowV1[],
	final = rows[rows.length - 1]!.cursor.sequence,
) =>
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

describe("a message its sender deleted (#5097)", () => {
	it("stands where it stood, in its turn, and the row that tells of the delete draws nothing", () => {
		const turn = [
			lifecycle("turn_started", "first"),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			answered("Both are done."),
			lifecycle("turn_completed", "first"),
		];
		expect(shown(turn)).toEqual([["fix the build", "and run clippy", "Both are done."]]);

		const after = [
			...turn.slice(0, 2),
			gone(turn[2]!, "message"),
			...turn.slice(3),
			row(deleted("second"), "second"),
		];
		expect(shown(after)).toEqual([["fix the build", "(deleted)", "Both are done."]]);
		// The message before it is the person's newest that stands.
		const blocks = projectAgentChatTranscript(after);
		const newest = transcriptTailFacts(blocks).lastUserKey;
		const rows = blocks.flatMap((block) => (block.kind === "turn" ? block.rows : [block.row]));
		expect(rows.find(({ key }) => key === newest)?.timeline.item.clientMessageId).toBe("first");
	});

	it("draws once where it was given again: its first row only tells of the delete", () => {
		const cut = [
			lifecycle("turn_started", "first"),
			said("fix the build", "first"),
			lifecycle("turn_failed", "first", "runtime_replaced"),
			row({ type: "queued_input", state: "dispatched" }, "first-queued"),
			lifecycle("turn_started", "first-queued"),
			said("fix the build", "first-queued"),
			answered("It builds."),
			lifecycle("turn_completed", "first-queued"),
		];
		const before = shown(cut);
		expect(before.flat().filter((words) => words === "fix the build")).toHaveLength(1);

		const after = [
			...cut.slice(0, 1),
			gone(cut[1]!),
			...cut.slice(2, 5),
			gone(cut[5]!, "message"),
			...cut.slice(6),
			row(deleted("first"), "first"),
			row(deleted("first-queued"), "first-queued"),
		];
		// Every row stays as it was drawn, the line that says the turn was cut
		// and its message queued again too. The sentence stands where the
		// message stood.
		expect(shown(after)).toEqual(
			before.map((block) =>
				block.map((words) => (words === "fix the build" ? "(deleted)" : words)),
			),
		);
	});

	it("has nothing under it: no word that its delivery could not be confirmed", () => {
		const rows = [
			lifecycle("turn_started", "first"),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			unconfirmed("first"),
			unconfirmed("second"),
		];
		expect(shown(rows)).toEqual([
			["fix the build (unconfirmed)", "and run clippy (unconfirmed)"],
		]);
		const after = [
			...rows.slice(0, 2),
			gone(rows[2]!, "message"),
			rows[3]!,
			gone(rows[4]!, "unconfirmed"),
			row(deleted("second"), "second"),
		];
		expect(shown(after)).toEqual([["fix the build (unconfirmed)", "(deleted)"]]);
	});

	it("is read again from the backend when a live delta tells of the delete", () => {
		const [begun, first, second, word] = [
			lifecycle("turn_started", "first"),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			unconfirmed("second"),
		];
		const told = pageOf([row(deleted("second"), "second")]);
		const reset = "agent_chat_timeline_reset_required";
		// The page holds the message, or Dure's word about its delivery.
		expect(() => convergeAgentChatDelta(pageOf([begun, first, second]), told, expected)).toThrow(reset);
		expect(() => convergeAgentChatDelta(pageOf([word]), told, expected)).toThrow(reset);
		// It holds neither: the row is one more row, which draws nothing.
		const held = pageOf([begun, first]);
		const next = convergeAgentChatDelta(held, told, expected);
		expect(next.rows).toEqual([...held.rows, ...told.rows]);
		// The backend's own page, read after the delete, needs no second read.
		const fresh = pageOf([begun, first, gone(second, "message"), gone(word, "unconfirmed")]);
		expect(convergeAgentChatDelta(fresh, told, expected).rows).toHaveLength(5);
	});

	it("keeps the row read after the delete where an earlier read of it comes late", () => {
		const [begun, first, second, word] = [
			lifecycle("turn_started", "first"),
			said("fix the build", "first"),
			said("and run clippy", "second"),
			unconfirmed("second"),
		];
		const end = lifecycle("turn_completed", "first");
		// The page was read again after the delete. A request for the rows
		// above it, made before, still holds them as they were.
		const older = pageOf([begun, first], 1);
		const current = pageOf([gone(second, "message"), gone(word, "unconfirmed"), end]);
		const requested = pageOf([second, word, end]);
		const whole = convergeAgentChatHistory(current, requested, older, expected);
		expect(shown(whole.rows)).toEqual([["fix the build", "(deleted)"]]);
		// A turn's row shows the message's copy since: this row is no longer
		// its place. And its provider named the message since: the row under
		// it reads as confirmed.
		const confirmed: AgentTimelineRowV1 = {
			...word,
			item: {
				...word.item,
				body: {
					type: "provider_evidence",
					namespace: "dure.delivery",
					kind: "confirmed",
					value: { clientMessageId: "second" },
				},
			},
		};
		const later = pageOf([gone(second), confirmed, end]);
		for (const [held, asked] of [
			[later, current],
			[current, later],
		] as const) {
			const read = convergeAgentChatHistory(held, asked, older, expected);
			expect(read.rows.slice(2)).toEqual(later.rows);
		}
		// Two reads that are not of one row are still refused.
		const other = pageOf([{ ...second, item: { ...second.item, itemId: "another" } }, word, end]);
		expect(() => convergeAgentChatHistory(current, other, older, expected)).toThrow(
			"agent_chat_history_row_conflict",
		);
	});
});
