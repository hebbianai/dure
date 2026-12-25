import { describe, expect, it } from "vitest";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

type Body = AgentTimelineRowV1["item"]["body"];

const at = (
	sequence: number,
	clientMessageId: string | null,
	body: Body,
): AgentTimelineRowV1 => ({
	cursor: { epoch: "timeline-1", sequence },
	item: {
		itemId: `item-${sequence}`,
		turnId: null,
		clientMessageId,
		providerMessageId: null,
		body,
		createdAtMs: sequence * 1_000,
	},
});
const life = (
	sequence: number,
	state: Extract<Body, { type: "lifecycle" }>["state"],
	clientMessageId: string | null = null,
	detail: string | null = null,
) => at(sequence, clientMessageId, { type: "lifecycle", state, detail });
const said = (
	sequence: number,
	clientMessageId: string | null,
	markdown: string,
	role: "user" | "assistant" = "user",
) => at(sequence, clientMessageId, { type: "message", role, markdown });

const QUESTION = "What is the capital of France?";
const WAITS_AGAIN = [{ clientMessageId: "m1-queued" }];

/** A conversation whose provider was stopped before it read "m1", as its
 * backend records it (#3633): the turn fails as its runtime is replaced, and
 * the message waits again under its second ID. */
const cut = [
	life(1, "session_ready"),
	life(2, "turn_started", "m1"),
	said(3, "m1", QUESTION),
	at(4, "m1", {
		type: "provider_evidence",
		namespace: "provider.claude",
		kind: "prompt_submitted",
		value: {},
	}),
	life(5, "session_exited", null, '{"code":null,"signal":"SIGKILL"}'),
	life(6, "turn_failed", "m1", "runtime_replaced"),
	at(7, "m1-queued", { type: "queued_input", state: "queued" }),
];
/** The same conversation once it came back and ran the message. */
const given = [
	...cut,
	life(8, "session_ready"),
	at(9, "m1-queued", { type: "queued_input", state: "dispatched" }),
	life(10, "turn_started", "m1-queued"),
	said(11, "m1-queued", QUESTION),
	said(12, null, "Paris.", "assistant"),
	life(13, "turn_completed", "m1-queued"),
];

/** What the transcript draws of a page, a word for each row outside a turn.
 * A queue's state rows draw nothing. */
function drawn(
	rows: readonly AgentTimelineRowV1[],
	queued: readonly { clientMessageId: string }[] = [],
) {
	const words = (body: Body) =>
		body.type === "message"
			? body.markdown
			: body.type === "lifecycle"
				? body.state
				: body.type;
	return projectAgentChatTranscript(rows, queued).flatMap((block) => {
		if (block.kind === "turn")
			return [
				{
					turn: block.state,
					holds: block.rows.map(({ timeline }) => words(timeline.item.body)),
				},
			];
		const { body } = block.row.timeline.item;
		if (body.type === "queued_input") return [];
		return [block.row.queuedAgain ? "queued again" : words(body)];
	});
}

describe("a message Dure queued again after its provider ended unread", () => {
	it("leaves the turn that was cut as one line while the message waits", () => {
		expect(drawn(cut, WAITS_AGAIN)).toEqual(["session_exited", "queued again"]);
		// The queue's own row says so too, once the message left the queue.
		expect(drawn(cut)).toEqual(["session_exited", "queued again"]);
	});

	it("shows the message once, in the turn that runs it", () => {
		expect(drawn(given)).toEqual([
			"session_exited",
			"queued again",
			{ turn: "completed", holds: [QUESTION, "Paris."] },
		]);
	});

	it("reads the same when the page starts below the turn's start", () => {
		expect(drawn(given.slice(5))).toEqual([
			"queued again",
			{ turn: "completed", holds: [QUESTION, "Paris."] },
		]);
	});

	it("keeps what else the cut turn held", () => {
		const steered = at(4, "remote-1", {
			type: "notice",
			notice: {
				kind: "remote_message",
				revision: "remote-message",
				sender: { label: "builder" },
			},
			markdown: "The build is green.",
		});
		expect(
			drawn([...cut.slice(0, 3), steered, ...cut.slice(4)], WAITS_AGAIN),
		).toEqual(["notice", "session_exited", "queued again"]);
	});

	it("keeps a cut turn whose message was not queued again as it was", () => {
		expect(drawn(cut.slice(0, 6))).toEqual([
			{ turn: "interrupted", holds: [QUESTION] },
			"session_exited",
			"turn_failed",
		]);
	});

	it("keeps a turn that failed for another reason as it was", () => {
		const failed = [
			...cut.slice(0, 3),
			life(6, "turn_failed", "m1", "provider_error"),
			cut[6]!,
		];
		expect(drawn(failed, WAITS_AGAIN)).toEqual([
			{ turn: "failed", holds: [QUESTION] },
		]);
	});
});
