import { describe, expect, it } from "vitest";
import { withoutCutNotice } from "@/lib/agents/attachmentPrompt";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { presentUserMessage } from "@/lib/agents/chat/messageImages";
import { cutNoticeWith } from "@/test/cutNoticeFixture";
import { showInputOnce } from "../../../../cli/lib/contracts/agent-input-shown-once.mjs";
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
		expect(
			rows.filter((row) => !once.rows.includes(row)).map((row) => row.item.itemId),
		).toEqual(vector.leftOut);
		expect([...once.queuedAgainRows.keys()].sort()).toEqual(vector.queuedAgain);
		// What each message of a person says to them: the message alone, where
		// its row holds Dure's notice of a cut turn around it.
		const { asWritten = {} } = vector as { asWritten?: Record<string, string> };
		for (const { item } of rows) {
			if (item.body.type !== "message" || item.body.role !== "user") continue;
			expect(withoutCutNotice(item.body.markdown)).toBe(
				asWritten[item.itemId] ?? item.body.markdown,
			);
		}
	});
});

describe("messages steered into a cut turn", () => {
	const page = (name: string) => {
		const vector = vectors.cases.find((entry) => entry.case === name);
		if (!vector) throw new Error(`no case "${name}"`);
		return {
			rows: vector.rows as unknown as AgentTimelineRowV1[],
			queued: vector.queued.map((clientMessageId) => ({ clientMessageId })),
		};
	};

	it("leave the page with the one that began it, under one line for both", () => {
		const { rows, queued } = page("two messages of one cut turn were queued again");
		expect([...showInputOnce(rows, queued).queuedAgainRows]).toEqual([["item-6", 2]]);
		expect(drawn(rows, queued)).toEqual([
			"session_exited",
			"queued again",
			{
				turn: "completed",
				holds: ["What is the capital of France?", "And of Italy?", "Paris, and Rome."],
			},
		]);
	});

	it("stays where its own copy left the queue unsent, and the line counts one", () => {
		const { rows, queued } = page(
			"of two messages of a cut turn, the steered one's copy left the queue unsent",
		);
		expect([...showInputOnce(rows, queued).queuedAgainRows]).toEqual([["item-6", 1]]);
		// The message its person took back shows nowhere else.
		expect(drawn(rows, queued)).toEqual(["And of Italy?", "session_exited", "queued again"]);
	});

	it("leaves a turn whose own message does not wait again as it failed", () => {
		const { rows, queued } = page(
			"of two messages of a cut turn, the first one's copy left the queue unsent",
		);
		expect(showInputOnce(rows, queued).queuedAgainRows.size).toBe(0);
		expect(drawn(rows, queued)).toEqual([
			{ turn: "interrupted", holds: ["What is the capital of France?"] },
			"session_exited",
			"turn_failed",
		]);
	});

	it("leave the page once Dure's notice of the cut, which holds them all, runs", () => {
		const { rows, queued } = page(
			"the copy is Dure's notice of the cut, which holds each message of the turn",
		);
		expect([...showInputOnce(rows, queued).queuedAgainRows]).toEqual([["item-5", 2]]);
		const notice = rows[9]?.item.body;
		if (notice?.type !== "message") throw new Error("the notice's row");
		expect(drawn(rows, queued)).toEqual([
			"queued again",
			{ turn: "completed", holds: [notice.markdown, "Paris, and Rome."] },
		]);
		// The notice's words are the agent's: the bubble shows the messages.
		expect(presentUserMessage(notice.markdown).text).toBe(
			"What is the capital of France?\n\nAnd of Italy?",
		);
	});

	it("stays in the cut turn while that notice waits in the queue", () => {
		const { rows, queued } = page(
			"while that notice waits in the queue, a message steered into the cut turn stays in it",
		);
		expect([...showInputOnce(rows, queued).queuedAgainRows]).toEqual([["item-5", 1]]);
		expect(drawn(rows, queued)).toEqual(["And of Italy?", "queued again"]);
	});

	it("count a notice of Dure's own that joined the turn", () => {
		const { rows, queued } = page(
			"a notice that joined a cut turn was queued again with the message that began it",
		);
		expect([...showInputOnce(rows, queued).queuedAgainRows]).toEqual([["item-6", 2]]);
	});

	it("leave a notice whose copy left the queue unsent in the turn it began", () => {
		const { rows, queued } = page(
			"a notice that began a cut turn stays in it once its copy left the queue unsent",
		);
		const once = showInputOnce(rows, queued);
		expect(once.queuedAgainRows.size).toBe(0);
		expect(once.rows).toEqual(rows);
	});

	it("counts the messages whose rows the page holds", () => {
		const counted = (name: string) => {
			const { rows, queued } = page(name);
			return [...showInputOnce(rows, queued).queuedAgainRows.values()];
		};
		expect(
			counted("a page begins between two messages of a cut turn that were queued again"),
		).toEqual([2]);
		// A page that begins below the second message cannot tell that it was
		// one of the turn's: the line says one until the older rows load.
		expect(
			counted("a page begins below two messages of a cut turn that were queued again"),
		).toEqual([1]);
	});
});

describe("a follow-up its provider refused as a steer", () => {
	const page = (name: string) => {
		const vector = vectors.cases.find((entry) => entry.case === name);
		if (!vector) throw new Error(`no case "${name}"`);
		return vector.rows as unknown as AgentTimelineRowV1[];
	};
	// The journal keeps the steer's row in the turn that never took it.
	const ran = page("a turn took the copy of a follow-up whose steer was refused");

	it("leaves the turn it joined while its copy waits in the queue", () => {
		// Up to the end of that turn: the copy waits, as its queue row says.
		expect(drawn(ran.slice(0, 8), [{ clientMessageId: "q1-queued" }])).toEqual([
			{ turn: "completed", holds: ["Run the tests.", "All passed."] },
		]);
	});

	it("shows once, in the turn that runs its copy", () => {
		expect(drawn(ran)).toEqual([
			{ turn: "completed", holds: ["Run the tests.", "All passed."] },
			{ turn: "completed", holds: ["And the linter.", "Clean."] },
		]);
	});

	it("is none of the messages a later cut of that turn queued again", () => {
		const cut = page(
			"a follow-up refused as a steer stays out of a turn that was cut afterwards, and that turn's message waits again",
		);
		// Both wait: the follow-up by the refusal, the turn's own message by the cut.
		const waiting = [{ clientMessageId: "d1-queued" }, { clientMessageId: "m1-queued" }];
		expect([...showInputOnce(cut, waiting).queuedAgainRows]).toEqual([["item-6", 1]]);
		expect(drawn(cut, waiting)).toEqual(["session_exited", "queued again"]);
	});

	it("stays none of them once turns took both copies", () => {
		const taken = page(
			"turns took the copies of a cut turn's message and of a follow-up refused in that turn before",
		);
		expect([...showInputOnce(taken, []).queuedAgainRows]).toEqual([["item-6", 1]]);
		const shows = drawn(taken);
		expect(shows.slice(0, 3)).toEqual([
			"session_exited",
			"queued again",
			{ turn: "completed", holds: ["What is the capital of France?", "Paris."] },
		]);
		expect(shows.slice(3)).toMatchObject([{ holds: ["And of Italy?"] }]);
	});

	it("leaves the turn when it was sent while the turn ran, by the queue alone", () => {
		const sent = page(
			"a message sent while a turn ran and refused as a steer, by the queue alone",
		);
		expect(showInputOnce(sent, [{ clientMessageId: "d1-queued" }]).rows).toEqual(
			sent.slice(0, 2),
		);
		// Before the refusal nothing waits under its second ID, and it stays.
		expect(showInputOnce(sent, []).rows).toEqual(sent);
	});
});

describe("a message Dure's notice of a cut turn gave again", () => {
	const NOTICE = cutNoticeWith(QUESTION);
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

	it("shows the message once, below the line, in the turn the notice began", () => {
		expect(drawn(told)).toEqual([
			"queued again",
			{ turn: "completed", holds: [NOTICE, "Paris."] },
		]);
		// The notice's words are the agent's: the bubble shows the message.
		expect(presentUserMessage(NOTICE).text).toBe(QUESTION);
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
