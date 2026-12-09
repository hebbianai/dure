import { describe, expect, it } from "vitest";
import { readAnswer, readReply, readWatched } from "@/lib/team/client/contract";

// Documents as the core writes them: `crates/dure-app/team/testdata/wire-v1.json`
// at the core train's tip. Read that file here once the train is on main.
const GOLDEN = {
	conversations: {
		answer: "conversations",
		with: {
			items: [
				{
					conversation: { id: "cnv-1", kind: "channel", visibility: "open", name: "general", lastSeq: 7, purgedThrough: 2 },
					lastReadSeq: 5,
					unread: 2,
					mentions: 1,
					notifications: { level: "mentions", mutedUntilMs: 60000 },
				},
				{
					conversation: { id: "cnv-2", kind: "dm", visibility: "private", parties: ["prn-mina", "prn-theo"], lastSeq: 0, purgedThrough: 0 },
					lastReadSeq: 0,
					unread: 0,
					mentions: 0,
				},
			],
			next: "cnv-2",
			validUntilMs: 9000,
		},
	},
	messages: {
		answer: "messages",
		with: {
			messages: [
				{
					id: "msg-2", conversation: "cnv-1", seq: 2, author: "prn-000004", onBehalfOf: ["prn-theo"], body: "",
					mentions: [], clientId: "c-2", createdAtMs: 2000, editedAtMs: 2500, deletedAtMs: 3000, replies: 0,
					notDelivered: [{ agent: "prn-000005", limit: "conversation.agent_run" }],
				},
			],
			more: true,
		},
	},
	watched: {
		answer: "watched",
		with: {
			gap: true,
			events: [
				{ seq: 41, event: { event: "conversation", id: "cnv-1", kind: "channel", visibility: "private", name: "plans", lastSeq: 3, purgedThrough: 0 } },
				{ seq: 42, event: { event: "posted", id: "msg-3", conversation: "cnv-1", seq: 3, author: "prn-theo", onBehalfOf: [], body: "looks good", mentions: [], clientId: "c-3", createdAtMs: 4000, replies: 0 } },
				{ seq: 43, event: { event: "reacted", conversation: "cnv-1", seq: 3, reactions: [{ emoji: "🎉", by: ["prn-mina"] }] } },
				{ seq: 44, event: { event: "purged", conversation: "cnv-1", through: 2 } },
				{ seq: 45, event: { event: "entered", conversation: "cnv-1", principal: "prn-zoe" } },
				{ seq: 46, event: { event: "left", conversation: "cnv-1", principal: "prn-zoe" } },
			],
			next: 46,
			more: false,
		},
	},
};

describe("readAnswer", () => {
	it("reads a list of conversations, with what was not read", () => {
		const answer = readAnswer(GOLDEN.conversations);
		expect(answer).toMatchObject({ answer: "conversations", next: "cnv-2" });
		expect("refused" in answer || answer.answer !== "conversations" ? [] : answer.items).toEqual([
			{ conversation: { id: "cnv-1", kind: "channel", visibility: "open", name: "general", lastSeq: 7, purgedThrough: 2 }, lastReadSeq: 5, unread: 2, mentions: 1 },
			{ conversation: { id: "cnv-2", kind: "dm", visibility: "private", parties: ["prn-mina", "prn-theo"], lastSeq: 0 }, lastReadSeq: 0, unread: 0, mentions: 0 },
		]);
	});

	it("reads a message page, a deleted message and why an agent was not reached", () => {
		expect(readAnswer(GOLDEN.messages)).toEqual({
			answer: "messages",
			more: true,
			messages: [
				{
					id: "msg-2", conversation: "cnv-1", seq: 2, author: "prn-000004", onBehalfOf: ["prn-theo"], body: "",
					mentions: [], clientId: "c-2", createdAtMs: 2000, editedAtMs: 2500, deletedAtMs: 3000, replies: 0,
					notDelivered: [{ agent: "prn-000005", reason: "conversation.agent_run" }],
				},
			],
		});
	});


	it("reads what a newer host says as unknown, and a broken document as unreadable", () => {
		expect(readAnswer({ answer: "something_new", with: { x: 1 } })).toEqual({ answer: "unknown" });
		expect(readAnswer({ with: [] })).toEqual({ refused: { reason: "unreadable" } });
		expect(readAnswer("not a document")).toEqual({ refused: { reason: "unreadable" } });
	});

	it("reads a message it cannot trust a field of without that field", () => {
		const answer = readAnswer({ answer: "messages", with: { more: false, messages: [{ id: 1 }, { ...GOLDEN.messages.with.messages[0], reactions: "lots" }] } });
		expect(answer).toMatchObject({ messages: [{ id: "msg-2" }] });
		expect("refused" in answer || answer.answer !== "messages" ? null : answer.messages[0].reactions).toBeUndefined();
	});
});

describe("refusals", () => {
	it.each([
		[{ refused: "denied", why: "no_grant" }, { reason: "denied" }],
		[{ refused: "invalid_body", why: "too_long" }, { reason: "invalid_body.too_long" }],
		[{ refused: "limited", why: { limit: "member.mentions", digest: false, untilMs: 600000 } }, { reason: "member.mentions", untilMs: 600000 }],
		[{ refused: "limited", why: { limit: "member.storage", digest: false, untilMs: null } }, { reason: "member.storage" }],
		[{ refused: "unknown_message" }, { reason: "unknown_message" }],
		[{ refused: "unsupported" }, { reason: "unsupported" }],
	])("%j is said as %j", (document, notice) => {
		expect(readAnswer(document)).toEqual({ refused: notice });
		expect(readReply(document)).toEqual({ refused: notice });
	});
});

describe("readWatched", () => {
	it("reads every event the client folds in, and keeps no log number", () => {
		const watched = readWatched(GOLDEN.watched.with);
		expect(watched?.gap).toBe(true);
		expect(watched?.events.map((event) => event.event)).toEqual([
			"conversation", "posted", "reacted", "purged", "entered", "left",
		]);
		expect(Object.keys(watched ?? {}).sort()).toEqual(["events", "gap"]);
	});

	it("reads the events alone, as the device client hands them over", () => {
		const events = GOLDEN.watched.with.events.map((entry) => entry.event);
		expect(readWatched({ gap: false, events })).toEqual({
			gap: false,
			events: readWatched(GOLDEN.watched.with)?.events,
		});
	});

	it("reads an event a newer host sends as unknown, and a broken batch as none", () => {
		expect(readWatched({ events: [{ seq: 3, event: { event: "dreamed" } }, { event: "dreamed" }] })).toEqual({
			gap: false,
			events: [{ event: "unknown" }, { event: "unknown" }],
		});
		expect(readWatched({ gap: true })).toBeUndefined();
		expect(readWatched("not a batch")).toBeUndefined();
	});
});

describe("readReply", () => {
	it("reads what a command answered", () => {
		expect(readReply({ reply: "done" })).toEqual({ reply: "done" });
		expect(readReply({ reply: "conversation", id: "cnv-9" })).toEqual({ reply: "conversation", id: "cnv-9" });
		expect(readReply({ reply: "posted", seq: 4, notDelivered: [{ agent: "a", limit: "agent.incoming", untilMs: 9 }] })).toEqual({
			reply: "posted",
			seq: 4,
			notDelivered: [{ agent: "a", reason: "agent.incoming", untilMs: 9 }],
		});
		expect(readReply({ reply: "uploaded", attachment: "x" })).toEqual({ reply: "unknown" });
	});
});
