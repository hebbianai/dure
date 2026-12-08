import { describe, expect, it } from "vitest";
import type { TeamEvent } from "@/lib/team/client/contract";
import {
	applyWatched,
	emptyWorkspace,
	threadKey,
	withAnswer,
	withPage,
	followUps,
	replayEvents,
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

	it("keeps a reply out of the top level and asks for its root again, guessing no count", () => {
		const reply = { event: "posted", message: message(3, { threadRoot: 1 }) } as const;
		const state = applyWatched(workspace(), watched([[10, reply]]));
		expect(seqs(state)).toEqual([1, 2]);
		expect(state.timelines.get("c")?.messages[0].replies).toBe(1);
		expect(followUps(state, [{ event: reply }])).toEqual({ conversations: false, roots: [{ conversation: "c", seq: 1 }] });
		const thread = withAnswer(state, { answer: "messages", messages: [message(3, { threadRoot: 1 })], more: false }, { read: "thread", conversation: "c", root: 1, range: "latest" });
		const again = applyWatched(thread, watched([[11, reply]]));
		expect(again.threads.get(threadKey("c", 1))?.messages).toHaveLength(1);
		const refreshed = withAnswer(again, { answer: "messages", messages: [message(1, { replies: 2 })], more: true }, { read: "refresh", conversation: "c" });
		expect(refreshed.timelines.get("c")).toMatchObject({ atLatest: true, messages: [{ seq: 1, replies: 2 }, { seq: 2 }] });
	});

	it("never splices an old message into a window, however late it comes", () => {
		const late = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3) }], [11, { event: "posted", message: message(0) }]]));
		expect(seqs(late)).toEqual([1, 2, 3]);
		const replayed = replayEvents(late, [{ seq: 10, event: { event: "posted", message: message(3) } }]);
		expect(seqs(replayed)).toEqual([1, 2, 3]);
		expect(replayed.listed.get("c")).toMatchObject({ unread: 1 });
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

	it("asks for the list again when the person enters or leaves, passes over what it does not know, and marks a gap stale", () => {
		const leaving = { event: "left", conversation: "c", principal: "mina" } as const;
		const left = applyWatched(workspace(), watched([[10, leaving]]));
		expect(left.listed.has("c")).toBe(true);
		expect(followUps(left, [{ event: leaving }]).conversations).toBe(true);
		expect(followUps(left, [{ event: { event: "entered", conversation: "x", principal: "mina" } }]).conversations).toBe(true);
		expect(followUps(left, [{ event: { event: "entered", conversation: "c", principal: "zoe" } }]).conversations).toBe(false);
		const unknown = applyWatched(workspace(), watched([[10, { event: "unknown" }]]));
		expect(seqs(unknown)).toEqual([1, 2]);
		expect(unknown.cursor).toBe(10);
		expect(applyWatched(workspace(), watched([], true)).stale).toBe(true);
	});

	it("follows a log that began again below its cursor", () => {
		const far = applyWatched(workspace(), watched([[500, { event: "posted", message: message(3) }]]));
		const restarted = applyWatched(far, { gap: true, events: [{ seq: 1, event: { event: "posted", message: message(4) } }], next: 1, more: false });
		expect(restarted.cursor).toBe(1);
		const after = applyWatched(restarted, watched([[2, { event: "posted", message: message(5) }]]));
		expect(seqs(after)).toEqual([1, 2, 3, 4, 5]);
	});

	it("reads one's own post as read only by someone who had read everything, as the core does", () => {
		const own = { event: "posted", message: message(3, { author: "mina" }) } as const;
		expect(applyWatched(workspace(), watched([[10, own]])).listed.get("c")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		const behind = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3) }], [11, { event: "posted", message: message(4, { author: "mina" }) }]]));
		expect(behind.listed.get("c")).toMatchObject({ lastReadSeq: 2, unread: 2 });
	});

	it("counts nothing retention removed as unread", () => {
		const behind = applyWatched(workspace(), watched([[10, { event: "posted", message: message(3) }], [11, { event: "posted", message: message(4) }]]));
		const purged = applyWatched(behind, watched([[12, { event: "purged", conversation: "c", through: 3 }]]));
		expect(purged.listed.get("c")).toMatchObject({ unread: 1, conversation: { purgedThrough: 3 } });
	});

	it("lists a conversation it is told of, and asks for the list for its counts", () => {
		const told = { event: "conversation", conversation: { id: "d", kind: "dm", visibility: "private", parties: ["mina", "ray"], lastSeq: 2 } } as const;
		const before = workspace();
		const state = applyWatched(before, watched([[10, told]]));
		expect(state.listed.get("d")).toMatchObject({ conversation: { kind: "dm" }, unread: 0 });
		expect(followUps(before, [{ event: told }]).conversations).toBe(true);
	});

	it("counts the first post's mention when it comes with its conversation", () => {
		// The core writes the conversation as it is at sending: its newest
		// message already counts the post that follows it in the batch.
		const state = applyWatched(
			workspace(),
			watched([
				[10, { event: "conversation", conversation: { id: "e", kind: "channel", visibility: "open", name: "launch", lastSeq: 1 } }],
				[11, { event: "posted", message: message(1, { conversation: "e", mentions: ["mina"] }) }],
			]),
		);
		expect(state.listed.get("e")).toMatchObject({ unread: 1, mentions: 1, conversation: { lastSeq: 1 } });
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
