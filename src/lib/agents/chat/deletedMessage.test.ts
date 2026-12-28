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
/** What the backend says of the message `id` once its sender deleted it: as
 * that message's own row, `inPlace`, or as the row that tells of the delete. */
const deleted = (id: string, inPlace = false): Body => ({
	type: "provider_evidence",
	namespace: "dure.delivery",
	kind: "deleted",
	value: inPlace ? { clientMessageId: id, message: true } : { clientMessageId: id },
});
/** `read` as the backend gives that row after the delete. */
const gone = (read: AgentTimelineRowV1, inPlace = false): AgentTimelineRowV1 => ({
	...read,
	item: { ...read.item, body: deleted(read.item.clientMessageId ?? "", inPlace) },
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
			gone(turn[2]!, true),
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
			gone(cut[5]!, true),
			...cut.slice(6),
			row(deleted("first"), "first"),
			row(deleted("first-queued"), "first-queued"),
		];
		const drawn = shown(after);
		expect(drawn.flat().filter((words) => words === "(deleted)")).toHaveLength(1);
		expect(drawn.flat()).not.toContain("fix the build");
		// The line that says the turn was cut and its message queued again stays.
		expect(drawn.map((block) => block.length)).toEqual(before.map((block) => block.length));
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
			gone(rows[2]!, true),
			rows[3]!,
			gone(rows[4]!),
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
		const fresh = pageOf([begun, first, gone(second, true), gone(word)]);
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
		const current = pageOf([gone(second, true), gone(word), end]);
		const requested = pageOf([second, word, end]);
		const whole = convergeAgentChatHistory(current, requested, pageOf([begun, first], 1), expected);
		expect(shown(whole.rows)).toEqual([["fix the build", "(deleted)"]]);
		// Two reads that are not of one row are still refused.
		const other = pageOf([{ ...second, item: { ...second.item, itemId: "another" } }, word, end]);
		expect(() => convergeAgentChatHistory(current, other, pageOf([begun, first], 1), expected)).toThrow(
			"agent_chat_history_row_conflict",
		);
	});
});
