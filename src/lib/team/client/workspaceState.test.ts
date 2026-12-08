import { describe, expect, it } from "vitest";
import type { TeamEvent } from "@/lib/team/client/contract";
import {
	applyWatched,
	emptyWorkspace,
	threadKey,
	withAnswer,
	withPage,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamMessage } from "@/lib/team/teamModel";

const message = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: `m${seq}`,
	conversation: "c",
	seq,
	author: "ray",
	body: `message ${seq}`,
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
	...extra,
});

function workspace(): WorkspaceState {
	let state = emptyWorkspace({ id: "o", name: "Studio", personal: false, principal: "mina" });
	state = withAnswer(
		state,
		{
			answer: "conversations",
			items: [{ conversation: { id: "c", kind: "channel", visibility: "open", name: "design", lastSeq: 2 }, lastReadSeq: 2, unread: 0, mentions: 0 }],
		},
		{ read: "conversations", replace: true },
	);
	state = withAnswer(state, { answer: "messages", messages: [message(1, { replies: 1 }), message(2)], more: false }, { read: "timeline", conversation: "c", range: "latest" });
	return withAnswer(state, { answer: "members", members: ["mina", "ray"] }, { read: "members", conversation: "c" });
}

const watched = (events: [number, TeamEvent][], gap = false) => ({
	gap,
	events: events.map(([seq, event]) => ({ seq, event })),
	next: events.length ? events[events.length - 1][0] : 0,
	more: false,
});

const seqs = (state: WorkspaceState) => state.timelines.get("c")?.messages.map((each) => each.seq);

describe("withPage", () => {
	it("pages older and newer messages into one window, one copy per seq", () => {
		let window = withPage(undefined, "latest", { messages: [message(5), message(6)], more: true });
		expect(window).toMatchObject({ older: true, atLatest: true });
		window = withPage(window, { before: 5 }, { messages: [message(3), message(4)], more: false });
		expect(window.messages.map((each) => each.seq)).toEqual([3, 4, 5, 6]);
		expect(window.older).toBe(false);
		window = withPage(window, { after: 6 }, { messages: [message(6, { body: "newer copy" }), message(7)], more: false });
		expect(window.messages.map((each) => each.body)).toEqual(["message 3", "message 4", "message 5", "newer copy", "message 7"]);
	});
});

describe("applyWatched", () => {
	it("joins a posted message to the newest window and counts it unread and mentioned", () => {
		const state = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3, { mentions: ["mina"] }) }]]));
		expect(seqs(state)).toEqual([1, 2, 3]);
		expect(state.listed.get("c")).toMatchObject({ unread: 1, mentions: 1, conversation: { lastSeq: 3 } });
		expect(state.cursor).toBe(10);
	});

	it("reads one's own post as read, and the same post twice as one", () => {
		const own = { event: "posted", message: message(3, { author: "mina" }) } as const;
		const state = applyWatched(workspace(), watched([[10, own], [11, own]]));
		expect(seqs(state)).toEqual([1, 2, 3]);
		expect(state.listed.get("c")).toMatchObject({ unread: 0, lastReadSeq: 3 });
	});

	it("counts a reply on its root once, and keeps it out of the top level", () => {
		const reply = { event: "posted", message: message(3, { threadRoot: 1 }) } as const;
		const state = applyWatched(workspace(), watched([[10, reply]]));
		expect(seqs(state)).toEqual([1, 2]);
		expect(state.timelines.get("c")?.messages[0].replies).toBe(2);
		const thread = withAnswer(state, { answer: "messages", messages: [message(3, { threadRoot: 1 })], more: false }, { read: "thread", conversation: "c", root: 1, range: "latest" });
		const again = applyWatched(thread, watched([[11, { event: "posted", message: message(3, { threadRoot: 1 }) }]]));
		expect(again.timelines.get("c")?.messages[0].replies).toBe(2);
		expect(again.threads.get(threadKey("c", 1))?.messages).toHaveLength(1);
	});

	it("keeps an edited or deleted message in its place, with its reply count", () => {
		const state = applyWatched(
			workspace(),
			watched([
				[10, { event: "edited", message: message(1, { body: "fixed", editedAtMs: 9 }) }],
				[11, { event: "deleted", message: message(2, { body: "", deletedAtMs: 10 }) }],
			]),
		);
		expect(state.timelines.get("c")?.messages).toMatchObject([
			{ seq: 1, body: "fixed", replies: 1 },
			{ seq: 2, body: "", deletedAtMs: 10 },
		]);
	});

	it("sets reactions, drops purged messages and follows who is in the conversation", () => {
		const state = applyWatched(
			workspace(),
			watched([
				[10, { event: "reacted", conversation: "c", seq: 2, reactions: [{ emoji: "👍", by: ["ray"] }] }],
				[11, { event: "purged", conversation: "c", through: 1 }],
				[12, { event: "entered", conversation: "c", principal: "zoe" }],
				[13, { event: "left", conversation: "c", principal: "ray" }],
			]),
		);
		expect(state.timelines.get("c")?.messages).toMatchObject([{ seq: 2, reactions: [{ emoji: "👍" }] }]);
		expect(state.members.get("c")).toEqual(["mina", "zoe"]);
	});

	it("forgets a conversation the person left, passes over what it does not know, and marks a gap stale", () => {
		const left = applyWatched(workspace(), watched([[10, { event: "left", conversation: "c", principal: "mina" }]]));
		expect(left.listed.has("c")).toBe(false);
		expect(left.timelines.has("c")).toBe(false);
		const unknown = applyWatched(workspace(), watched([[10, { event: "unknown" }]]));
		expect(seqs(unknown)).toEqual([1, 2]);
		expect(unknown.cursor).toBe(10);
		expect(applyWatched(workspace(), watched([], true)).stale).toBe(true);
	});

	it("adds a conversation it is told of, unread up to its newest message", () => {
		const state = applyWatched(
			workspace(),
			watched([[10, { event: "conversation", conversation: { id: "d", kind: "dm", visibility: "private", parties: ["mina", "ray"], lastSeq: 2 } }]]),
		);
		expect(state.listed.get("d")).toMatchObject({ unread: 2, lastReadSeq: 0 });
	});

	it("applies nothing at or before its cursor", () => {
		const once = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3) }]]));
		const replay = applyWatched(once, watched([[10, { event: "posted", message: message(4) }]]));
		expect(seqs(replay)).toEqual([1, 2, 3]);
	});
});

describe("withReadMark", () => {
	it("clears what was read, and never moves a mark back", () => {
		const behind = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3, { mentions: ["mina"] }) }], [11, { event: "posted", message: message(4) }]]));
		expect(behind.listed.get("c")).toMatchObject({ unread: 2, mentions: 1 });
		const partway = withReadMark(behind, "c", 3);
		expect(partway.listed.get("c")).toMatchObject({ lastReadSeq: 3, unread: 1, mentions: 1 });
		const caughtUp = withReadMark(partway, "c", 99);
		expect(caughtUp.listed.get("c")).toMatchObject({ lastReadSeq: 4, unread: 0, mentions: 0 });
		expect(withReadMark(caughtUp, "c", 1)).toBe(caughtUp);
	});
});
