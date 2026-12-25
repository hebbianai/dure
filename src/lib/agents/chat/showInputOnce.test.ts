import { describe, expect, it } from "vitest";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { showInputOnce } from "@/lib/agents/chat/showInputOnce";
import vectors from "../../../../crates/dure-app/testdata/input-shown-once-v1.json";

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

type Drawn = string | { turn: string; holds: string[] };

/** What the transcript draws of a page, a word for each row outside a turn. */
function drawn(
	rows: readonly AgentTimelineRowV1[],
	queued: readonly { clientMessageId: string }[] = [],
): Drawn[] {
	const words = (body: Body) =>
		body.type === "message"
			? body.markdown
			: body.type === "lifecycle"
				? body.state
				: body.type;
	return projectAgentChatTranscript(rows, queued).flatMap((block): Drawn[] => {
		if (block.kind === "turn")
			return [
				{
					turn: block.state,
					holds: block.rows.map(({ timeline }) => words(timeline.item.body)),
				},
			];
		return [
			block.row.queuedAgain
				? "queued again"
				: words(block.row.timeline.item.body),
		];
	});
}

describe("input the journal holds under two IDs", () => {
	it.each(vectors.cases)("shows once, as the phone hub reads it: $case", (vector) => {
		const rows = vector.rows as AgentTimelineRowV1[];
		const once = showInputOnce(
			rows,
			vector.queued.map((clientMessageId) => ({ clientMessageId })),
		);
		const shown = new Map(once.rows.map((row) => [row.item.itemId, row]));
		expect(
			rows.filter((row) => !shown.has(row.item.itemId)).map((row) => row.item.itemId),
		).toEqual(vector.leftOut);
		expect([...once.queuedAgainRows].sort()).toEqual(vector.queuedAgain);
		// The rows that show other words than they hold, by what they show.
		expect(
			Object.fromEntries(
				rows.flatMap((row) => {
					const body = shown.get(row.item.itemId)?.item.body;
					return body?.type === "message" && body !== row.item.body
						? [[row.item.itemId, body.markdown]]
						: [];
				}),
			),
		).toEqual((vector as { asWritten?: Record<string, string> }).asWritten ?? {});
	});
});

describe("a message Dure's notice of a cut turn gave again", () => {
	const NOTICE = `Your last turn was cut off before it finished: Dure restarted this conversation's runtime. Nothing shows that you began on the message that started it, so here it is again:\n\n${QUESTION}\n\nIf you had begun on it, check what already happened before you repeat a step that changes something.`;
	/** A conversation whose provider Dure lost in a turn that held nothing but
	 * "m1", as its backend records it (#3633): the turn fails as its runtime
	 * is replaced, and the relaunched provider is given Dure's notice of the
	 * cut, which holds the message, under the message's second ID. */
	const told = [
		life(1, "session_ready"),
		life(2, "turn_started", "m1"),
		said(3, "m1", QUESTION),
		life(4, "turn_failed", "m1", "runtime_replaced"),
		life(5, "session_ready"),
		at(6, "m1-queued", { type: "queued_input", state: "queued" }),
		at(7, "m1-queued", { type: "queued_input", state: "dispatched" }),
		life(8, "turn_started", "m1-queued"),
		said(9, "m1-queued", NOTICE),
		said(10, null, "Paris.", "assistant"),
		life(11, "turn_completed", "m1-queued"),
	];

	it("shows the message once, as its person wrote it, below the line", () => {
		expect(drawn(told)).toEqual([
			"queued again",
			{ turn: "completed", holds: [QUESTION, "Paris."] },
		]);
	});

	it("shows what the agent was given where the page starts below the message", () => {
		expect(drawn(told.slice(3))).toEqual([
			"queued again",
			{ turn: "completed", holds: [NOTICE, "Paris."] },
		]);
	});

	it("leaves the journal's rows as they are", () => {
		const copy = told[8]!;
		showInputOnce(told, []);
		expect(copy.item.body).toEqual({ type: "message", role: "user", markdown: NOTICE });
	});
});

describe("a message Dure queued again after its provider ended unread", () => {
	it("leaves of the cut turn one line, below the session's exit, while the message waits", () => {
		// The queue's own row says that the message waits again…
		expect(drawn(cut)).toEqual(["session_exited", "queued again"]);
		// …and so does the queue, for a page that lacks that row.
		expect(drawn(cut.slice(0, 6), WAITS_AGAIN)).toEqual([
			"session_exited",
			"queued again",
		]);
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

	it("keeps what else the cut turn held, before the line", () => {
		const words = at(4, "m1", {
			type: "error",
			code: "provider_assistant_error",
			message: "Connection closed.",
		});
		expect(drawn([...cut.slice(0, 3), words, ...cut.slice(4)])).toEqual([
			"error",
			"session_exited",
			"queued again",
		]);
		// Also in a journal with no exit row between them.
		expect(drawn([...cut.slice(0, 3), words, ...cut.slice(5)])).toEqual([
			"error",
			"queued again",
		]);
	});

	it("keeps the cut turn as it was once its person took the message back out of the queue", () => {
		const withdrawn = [
			...cut,
			at(8, "m1-queued", { type: "queued_input", state: "canceled" }),
		];
		expect(drawn(withdrawn)).toEqual([
			{ turn: "interrupted", holds: [QUESTION] },
			"session_exited",
			"turn_failed",
		]);
	});

	it("keeps the cut turn as it was when the second ID was queued before the cut", () => {
		// An older backend's retry of input its provider may have taken: no
		// reader gives it, so the turn's message is the only place it shows.
		const retried = [...cut.slice(0, 3), cut[6]!, ...cut.slice(4, 6)];
		expect(drawn(retried)).toEqual([
			{ turn: "interrupted", holds: [QUESTION] },
			"session_exited",
			"turn_failed",
		]);
	});

	it("keeps the turn that ran the message as it is when that turn is cut too", () => {
		// The store queues a message again once: a second ID has none of its own.
		const cutAgain = [
			...given.slice(0, 11),
			life(12, "session_exited", null, '{"code":null,"signal":"SIGKILL"}'),
			life(13, "turn_failed", "m1-queued", "runtime_replaced"),
		];
		expect(drawn(cutAgain)).toEqual([
			"session_exited",
			"queued again",
			{ turn: "interrupted", holds: [QUESTION] },
			"session_exited",
			"turn_failed",
		]);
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
