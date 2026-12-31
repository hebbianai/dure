import { describe, expect, it } from "vitest";
import type { TeamEvent } from "@/lib/team/client/contract";
import {
	applyWatched,
	emptyWorkspace,
	threadKey,
	withAnswer,
	withNewest,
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
	state = withAnswer(
		state,
		{ answer: "channel_members", members: ["mina", "ray"] },
		{ read: "channel_members", conversation: "c" },
	);
	// Who is in is read first, as the store does.
	return withAnswer(
		state,
		{ answer: "people", people: ["mina", "ray"].map((id) => ({ kind: "person", id, name: id, handle: id })) },
		{ read: "people" },
	);
}

const watched = (events: TeamEvent[], gap = false) => ({ gap, events });

const seqs = (state: WorkspaceState) => state.timelines.get("c")?.messages.map((each) => each.seq);

describe("withPage", () => {
	it("keeps an omitted receipt only for the same message and resets it for new words", () => {
		const window = withNewest(undefined, { messages: [message(1, { receipt: "inSession" })], more: false });
		const read = (extra: Partial<TeamMessage>) => withNewest(window, { messages: [message(1, extra)], more: false }).messages[0].receipt;
		expect(read({})).toBe("inSession");
		expect(read({ body: "changed" })).toBe("sent");
		expect(read({ receipt: "sent" })).toBe("sent");
		expect(read({ id: "other" })).toBeUndefined();
		expect(read({ deletedAtMs: 123 })).toBeUndefined();
	});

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

describe("withNewest", () => {
	const page = (from: number, to: number, more: boolean, body = "first") => ({
		messages: Array.from({ length: to - from + 1 }, (_, index) => message(from + index, { body })),
		more,
	});
	const read = (window: ReturnType<typeof withNewest>) => window.messages.map((each) => each.seq);

	it("keeps the older pages, and takes the newest page as read last", () => {
		const window = withPage(withNewest(undefined, page(5, 8, true)), { before: 5 }, page(1, 4, false));
		const again = withNewest(window, page(6, 9, true, "again"));
		expect(read(again)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9]);
		expect(again.messages.map((each) => each.body)).toEqual([...Array(5).fill("first"), ...Array(4).fill("again")]);
		expect(again).toMatchObject({ older: false, atLatest: true });
	});

	it("leaves no gap where the two no longer meet", () => {
		const window = withNewest(withNewest(undefined, page(1, 4, false)), page(9, 12, true));
		expect(read(window)).toEqual([9, 10, 11, 12]);
		expect(window.older).toBe(true);
	});

	it("takes a page that holds everything as everything", () => {
		const window = withNewest(undefined, page(1, 4, false));
		expect(read(withNewest(window, page(3, 4, false)))).toEqual([3, 4]);
		expect(read(withNewest(window, { messages: [], more: false }))).toEqual([]);
	});
});

describe("a message the host says was removed", () => {
	const removed = (seq: number): TeamMessage => ({
		...message(seq, { body: "", deletedAtMs: 9 }),
		shownAs: "removed",
	});

	it("takes the place only of a copy the window holds, and adds none", () => {
		let window = withPage(undefined, "latest", { messages: [message(5), message(6)], more: false });
		window = withPage(window, "latest", { messages: [removed(5), message(6), removed(7)], more: false });
		expect(window.messages.map((each) => [each.seq, each.shownAs ?? "copy"])).toEqual([
			[5, "removed"],
			[6, "copy"],
		]);
		// Read afresh, with nothing held: nothing of it is shown.
		expect(withPage(undefined, "latest", { messages: [removed(5)], more: false }).messages).toEqual([]);
	});

	it("replaces a held copy when the watch tells of it", () => {
		const state = applyWatched(workspace(), watched([{ event: "deleted", message: removed(2) }]));
		expect(state.timelines.get("c")?.messages.map((each) => [each.seq, each.shownAs ?? "copy"])).toEqual([
			[1, "copy"],
			[2, "removed"],
		]);
	});

	it("takes the place only of the message it names, where it was and when", () => {
		const held = [message(5, { replies: 2 }), message(6, { deletedAtMs: 4, body: "", shownAs: "signed" })];
		const shown = (page: TeamMessage[]) =>
			withPage(withPage(undefined, "latest", { messages: held, more: false }), "latest", { messages: page, more: false })
				.messages.map((each) => [each.seq, each.shownAs ?? "copy"]);
		// Another's message at that number, one in a thread, or a deletion
		// its author signed: no removal is taken, and a newest page that
		// gives none of it shows none of it.
		expect(shown([{ ...removed(5), author: "zed" }, message(6, held[1])])).toEqual([[6, "signed"]]);
		expect(shown([{ ...removed(5), clientId: "other" }])).toEqual([]);
		expect(shown([{ ...removed(5), threadRoot: 3 }])).toEqual([]);
		expect(shown([message(5), removed(6)])).toEqual([[5, "copy"]]);
		// The one it names keeps its time and replies, and nothing it said.
		const window = withPage(withPage(undefined, "latest", { messages: held, more: false }), "latest", {
			messages: [{ ...removed(5), createdAtMs: 999, body: "still here", reactions: [{ emoji: "👍", by: ["ray"] }] }],
			more: false,
		});
		expect(window.messages[0]).toMatchObject({ seq: 5, shownAs: "removed", createdAtMs: 5, replies: 2, body: "", reactions: [] });
		// Read again, it stays.
		expect(withPage(window, "latest", { messages: [removed(5)], more: false }).messages.map((each) => each.shownAs)).toEqual([
			"removed",
		]);
	});

	it("from a root's count read again, replaces only the message it names, keeping when it was", () => {
		const refreshed = (state: WorkspaceState, fresh: TeamMessage) =>
			withAnswer(state, { answer: "messages", messages: [fresh], more: true }, { read: "refresh", conversation: "c" })
				.timelines.get("c")
				?.messages.find((each) => each.seq === 1);
		const held = workspace();
		expect(refreshed(held, { ...removed(1), author: "zed", replies: 4 })).toMatchObject({ body: "message 1", replies: 1 });
		const signedDeletion = applyWatched(
			held,
			watched([{ event: "deleted", message: message(1, { body: "", deletedAtMs: 4, shownAs: "signed" }) }]),
		);
		expect(refreshed(signedDeletion, removed(1))).toMatchObject({ shownAs: "signed" });
		expect(refreshed(held, { ...removed(1), createdAtMs: 999, replies: 4 })).toMatchObject({
			shownAs: "removed",
			createdAtMs: 1,
			replies: 4,
		});
	});

	it("from the watch, replaces only the message it names, and takes no reaction after", () => {
		const other = applyWatched(workspace(), watched([{ event: "deleted", message: { ...removed(2), author: "zed" } }]));
		expect(other.timelines.get("c")?.messages[1]).toMatchObject({ seq: 2, body: "message 2" });
		const state = applyWatched(
			workspace(),
			watched([
				{ event: "deleted", message: removed(2) },
				{ event: "reacted", conversation: "c", seq: 2, reactions: [{ emoji: "👍", by: ["ray"] }] },
			]),
		);
		expect(state.timelines.get("c")?.messages[1]).toMatchObject({ seq: 2, shownAs: "removed", reactions: [] });
	});
});

describe("applyWatched", () => {
	it("keeps reports excluded by the host when a personal notice arrives before opening", () => {
		const personal = emptyWorkspace({ id: "o", name: "Work", personal: true, principal: "mina" });
		const conversation = { id: "c", kind: "dm", visibility: "private", lastSeq: 2 } as const;
		const listed = withAnswer(
			personal,
			{ answer: "conversations", items: [{ conversation, lastReadSeq: 1, unread: 0, mentions: 0 }] },
			{ read: "conversations", replace: true },
		);
		const next = applyWatched(listed, watched([{ event: "posted", message: message(3) }]));
		expect(next.listed.get("c")).toMatchObject({ lastReadSeq: 1, unread: 1 });
		const replay = applyWatched(next, watched([{ event: "conversation", conversation }]));
		expect(replay.listed.get("c")).toMatchObject({ lastReadSeq: 1, unread: 1 });
		const opened = withReadMark(replay, "c", 3);
		expect(opened.listed.get("c")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		const own = applyWatched(opened, watched([{ event: "posted", message: message(4, { author: "mina" }) }]));
		expect(own.listed.get("c")).toMatchObject({ lastReadSeq: 4, unread: 0 });
	});

	it("joins a posted message to the newest window and counts it unread and mentioned", () => {
		const state = applyWatched(workspace(), watched([{ event: "posted", message: message(3, { mentions: ["mina"] }) }]));
		expect(seqs(state)).toEqual([1, 2, 3]);
		expect(state.listed.get("c")).toMatchObject({ unread: 1, mentions: 1, conversation: { lastSeq: 3 } });
	});

	it("reads one's own post as read, and the same post twice as one", () => {
		const own = { event: "posted", message: message(3, { author: "mina" }) } as const;
		const state = applyWatched(workspace(), watched([own, own]));
		expect(seqs(state)).toEqual([1, 2, 3]);
		expect(state.listed.get("c")).toMatchObject({ unread: 0, lastReadSeq: 3 });
	});

	it("keeps a reply out of the top level and asks for its root again, guessing no count", () => {
		const reply = { event: "posted", message: message(3, { threadRoot: 1 }) } as const;
		const state = applyWatched(workspace(), watched([reply]));
		expect(seqs(state)).toEqual([1, 2]);
		expect(state.timelines.get("c")?.messages[0].replies).toBe(1);
		expect(followUps(state, [reply])).toEqual({ conversations: false, people: false, roots: [{ conversation: "c", seq: 1 }] });
		const thread = withAnswer(state, { answer: "messages", messages: [message(3, { threadRoot: 1 })], more: false }, { read: "thread", conversation: "c", root: 1, range: "latest" });
		const again = applyWatched(thread, watched([reply]));
		expect(again.threads.get(threadKey("c", 1))?.messages).toHaveLength(1);
		const refreshed = withAnswer(again, { answer: "messages", messages: [message(1, { replies: 2 })], more: true }, { read: "refresh", conversation: "c" });
		expect(refreshed.timelines.get("c")).toMatchObject({ atLatest: true, messages: [{ seq: 1, replies: 2 }, { seq: 2 }] });
	});

	it("never splices an old message into a window, however late it comes", () => {
		const late = applyWatched(workspace(), watched([{ event: "posted", message: message(3) }, { event: "posted", message: message(0) }]));
		expect(seqs(late)).toEqual([1, 2, 3]);
		const replayed = replayEvents(late, [{ event: "posted", message: message(3) }]);
		expect(seqs(replayed)).toEqual([1, 2, 3]);
		expect(replayed.listed.get("c")).toMatchObject({ unread: 1 });
	});

	it("keeps Read on spacing changes and waits for a receipt for new words", () => {
		const read = (state: WorkspaceState, body: string, receipt: TeamMessage["receipt"] = "read") =>
			withAnswer(
				state,
				{
					answer: "messages",
					messages: [message(1, { body, receipt })],
					more: false,
				},
				{ read: "timeline", conversation: "c", range: "latest" },
			);
		const receipt = (state: WorkspaceState) =>
			state.timelines.get("c")?.messages[0].receipt;
		const edit = (state: WorkspaceState, body: string) =>
			applyWatched(
				state,
				watched([
					{ event: "edited", message: message(1, { body, editedAtMs: 8 }) },
				]),
			);
		const original = read(workspace(), "old words");
		expect(receipt(edit(original, "old \n words"))).toBe("read");
		expect(receipt(edit(original, "\uFEFFold words"))).toBe("sent");
		for (const status of ["waits", "none"] as const) {
			expect(receipt(edit(read(workspace(), "old words", status), "new words"))).toBe(status);
		}
		const updated = edit(original, "new words");
		expect(receipt(edit(read(workspace(), "old words", "inSession"), "new words"))).toBe("sent");
		expect(receipt(updated)).toBe("sent");
		expect(receipt(read(updated, "new words"))).toBe("read");
	});

	it("refreshes a personal row after an edit or deletion on watch", () => {
		const held = workspace();
		const state = { ...held, workspace: { ...held.workspace, personal: true } };
		for (const event of ["edited", "deleted"] as const) {
			expect(followUps(state, [{ event, message: message(1, { author: "mina" }) }]).roots)
				.toEqual([{ conversation: "c", seq: 1 }]);
		}
	});

	it("keeps a post-read retraction pending until the page confirms it, even on replay", () => {
		const read = message(1, { author: "mina", receipt: "read", agentDelivery: { previouslyTaken: false } });
		const events: TeamEvent[] = [{ event: "deleted", message: message(1, { author: "mina", body: "", deletedAtMs: 7 }) }];
		const refresh = (row: TeamMessage) => withAnswer(workspace(), { answer: "messages", messages: [row], more: false },
			{ read: "refresh", conversation: "c" });
		const replay = (row: TeamMessage) => replayEvents(refresh(row), events).timelines.get("c")?.messages[0];
		expect(replay(read)?.agentDelivery).toEqual({ previouslyTaken: true, retractionTaken: false });
		const told = { ...read, deletedAtMs: 7, agentDelivery: { previouslyTaken: true, retractionTaken: true } };
		expect(replay(told)?.agentDelivery).toEqual(told.agentDelivery);
	});

	it("refreshes a posted, edited or deleted personal reply in its open thread", () => {
		const reply = message(3, { author: "mina", threadRoot: 1 });
		const held = withAnswer(workspace(), { answer: "messages", messages: [reply], more: false },
			{ read: "thread", conversation: "c", root: 1, range: "latest" });
		const state = { ...held, workspace: { ...held.workspace, personal: true } };
		for (const event of ["posted", "edited", "deleted"] as const) {
			expect(followUps(state, [{ event, message: reply }]).roots)
				.toContainEqual({ conversation: "c", seq: 3, threadRoot: 1 });
		}
	});

	it("keeps an edited or deleted message in its place, with its reply count", () => {
		const state = applyWatched(
			workspace(),
			watched([
				{ event: "edited", message: message(1, { body: "fixed", editedAtMs: 9 }) },
				{ event: "deleted", message: message(2, { body: "", deletedAtMs: 10 }) },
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
				{ event: "reacted", conversation: "c", seq: 2, reactions: [{ emoji: "👍", by: ["ray"] }] },
				{ event: "purged", conversation: "c", through: 1 },
				{ event: "entered", conversation: "c", principal: "zoe" },
				{ event: "left", conversation: "c", principal: "ray" },
			]),
		);
		expect(state.timelines.get("c")?.messages).toMatchObject([{ seq: 2, reactions: [{ emoji: "👍" }] }]);
		expect(state.members.get("c")).toEqual(["mina", "zoe"]);
	});

	it("keeps whether the host has more members to list than its page held, as of the last read", () => {
		const asked = { read: "channel_members", conversation: "c" } as const;
		const paged = withAnswer(workspace(), { answer: "channel_members", members: ["mina"], next: "mina" }, asked);
		expect(paged.members.get("c")).toEqual(["mina"]);
		expect(paged.moreMembers.get("c")).toBe("mina");
		const whole = withAnswer(paged, { answer: "channel_members", members: ["mina", "ray"] }, asked);
		expect(whole.members.get("c")).toEqual(["mina", "ray"]);
		expect(whole.moreMembers.has("c")).toBe(false);
		// Another answer to the members read changes nothing.
		expect(withAnswer(paged, { answer: "granted", actions: [] }, asked)).toBe(paged);
	});

	it("adds a further page of members to the list it goes on from, naming nobody twice", () => {
		const first = { read: "channel_members", conversation: "c" } as const;
		const paged = withAnswer(workspace(), { answer: "channel_members", members: ["mina"], next: "mina" }, first);
		// Someone of a later page entered before that page was read.
		const entered = applyWatched(paged, watched([{ event: "entered", conversation: "c", principal: "ray" }]));
		const page = { answer: "channel_members", members: ["ray", "theo"], next: "theo" } as const;
		const more = withAnswer(entered, page, { ...first, after: "mina" });
		expect(more.members.get("c")).toEqual(["mina", "ray", "theo"]);
		expect(more.moreMembers.get("c")).toBe("theo");
		const whole = withAnswer(more, { answer: "channel_members", members: ["zoe"] }, { ...first, after: "theo" });
		expect(whole.members.get("c")).toEqual(["mina", "ray", "theo", "zoe"]);
		expect(whole.moreMembers.has("c")).toBe(false);
	});

	it("passes over a further page the list no longer goes on from", () => {
		const first = { read: "channel_members", conversation: "c" } as const;
		const paged = withAnswer(workspace(), { answer: "channel_members", members: ["mina"], next: "mina" }, first);
		const page = { answer: "channel_members", members: ["zoe"] } as const;
		expect(withAnswer(paged, page, { ...first, after: "ray" })).toBe(paged);
		const whole = withAnswer(workspace(), { answer: "channel_members", members: ["mina", "ray"] }, first);
		expect(withAnswer(whole, page, { ...first, after: "mina" })).toBe(whole);
	});

	it("asks for the people again when who is in the organization changed, and changes nothing by itself", () => {
		const held = workspace();
		expect(replayEvents(held, [{ event: "members" }])).toBe(held);
		expect(followUps(held, [{ event: "members" }, { event: "members" }])).toEqual({ conversations: false, people: true, roots: [] });
	});

	it("asks for the people again once an event names someone they don't, once each until a gap", () => {
		const held = workspace();
		const dm = { id: "d", kind: "dm", visibility: "private", parties: ["mina", "agent"], lastSeq: 1 } as const;
		expect(followUps(held, [{ event: "conversation", conversation: dm }]).people).toBe(true);
		expect(followUps(held, [{ event: "entered", conversation: "d", principal: "agent" }]).people).toBe(true);
		expect(followUps(held, [{ event: "posted", message: message(1, { conversation: "d", author: "agent" }) }]).people).toBe(true);
		// Nobody new: nothing to ask.
		const known = { ...dm, parties: ["mina", "ray"] } as const;
		expect(followUps(held, [{ event: "conversation", conversation: known }]).people).toBe(false);
		expect(followUps(held, [{ event: "entered", conversation: "c", principal: "ray" }]).people).toBe(false);
		expect(followUps(held, [{ event: "posted", message: message(3) }]).people).toBe(false);
		// Once each: one the people never name costs one read, not one a batch.
		const ghost = { event: "posted", message: message(3, { author: "agent" }) } as const;
		const asked = applyWatched(held, watched([ghost]));
		expect(followUps(asked, [{ event: "posted", message: message(4, { author: "agent" }) }]).people).toBe(false);
		expect(followUps(asked, [{ event: "posted", message: message(4, { author: "zoe" }) }]).people).toBe(true);
		// A gap reads everything again; after it, they are asked about anew.
		expect(followUps(applyWatched(asked, watched([], true)), [ghost]).people).toBe(true);
	});

	it("asks for the list again once a newer version came, as the one before counts as unread no more", () => {
		const newer = message(3, { replaces: { first: 2 } });
		expect(followUps(workspace(), [{ event: "posted", message: newer }]).conversations).toBe(true);
		expect(followUps(workspace(), [{ event: "posted", message: message(3) }]).conversations).toBe(false);
	});

	it("asks for the list again when the person enters or leaves, passes over what it does not know, and marks a gap stale", () => {
		const leaving = { event: "left", conversation: "c", principal: "mina" } as const;
		const left = applyWatched(workspace(), watched([leaving]));
		expect(left.listed.has("c")).toBe(true);
		expect(followUps(left, [leaving]).conversations).toBe(true);
		expect(followUps(left, [{ event: "entered", conversation: "x", principal: "mina" }]).conversations).toBe(true);
		expect(followUps(left, [{ event: "entered", conversation: "c", principal: "zoe" }]).conversations).toBe(false);
		const unknown = applyWatched(workspace(), watched([{ event: "unknown" }]));
		expect(seqs(unknown)).toEqual([1, 2]);
		expect(applyWatched(workspace(), watched([], true)).stale).toBe(true);
	});

	it("marks a gap stale and still applies what came with it", () => {
		const restarted = applyWatched(workspace(), watched([{ event: "posted", message: message(3) }], true));
		expect(restarted.stale).toBe(true);
		expect(seqs(restarted)).toEqual([1, 2, 3]);
		expect(applyWatched(restarted, watched([])).stale).toBe(true);
	});

	it("reads one's own post as read only by someone who had read everything, as the core does", () => {
		const own = { event: "posted", message: message(3, { author: "mina" }) } as const;
		expect(applyWatched(workspace(), watched([own])).listed.get("c")).toMatchObject({ lastReadSeq: 3, unread: 0 });
		const behind = applyWatched(workspace(), watched([{ event: "posted", message: message(3) }, { event: "posted", message: message(4, { author: "mina" }) }]));
		expect(behind.listed.get("c")).toMatchObject({ lastReadSeq: 2, unread: 2 });
	});

	it("counts nothing retention removed as unread", () => {
		const behind = applyWatched(workspace(), watched([{ event: "posted", message: message(3) }, { event: "posted", message: message(4) }]));
		const purged = applyWatched(behind, watched([{ event: "purged", conversation: "c", through: 3 }]));
		expect(purged.listed.get("c")).toMatchObject({ unread: 1, conversation: { purgedThrough: 3 } });
	});

	it("lists a conversation it is told of, and asks for the list for its counts", () => {
		const told = { event: "conversation", conversation: { id: "d", kind: "dm", visibility: "private", parties: ["mina", "ray"], lastSeq: 2 } } as const;
		const before = workspace();
		const state = applyWatched(before, watched([told]));
		expect(state.listed.get("d")).toMatchObject({ conversation: { kind: "dm" }, unread: 0 });
		expect(followUps(before, [told]).conversations).toBe(true);
	});

	it("counts the first post's mention when it comes with its conversation", () => {
		// The core writes the conversation as it is at sending: its newest
		// message already counts the post that follows it in the batch.
		const state = applyWatched(
			workspace(),
			watched([
				{ event: "conversation", conversation: { id: "e", kind: "channel", visibility: "open", name: "launch", lastSeq: 1 } },
				{ event: "posted", message: message(1, { conversation: "e", mentions: ["mina"] }) },
			]),
		);
		expect(state.listed.get("e")).toMatchObject({ unread: 1, mentions: 1, conversation: { lastSeq: 1 } });
	});

	it("applies an event the watch hands over twice as once", () => {
		const posted = { event: "posted", message: message(3, { mentions: ["mina"] }) } as const;
		const once = applyWatched(workspace(), watched([posted]));
		const twice = applyWatched(once, watched([posted, { event: "purged", conversation: "c", through: 1 }]));
		const again = applyWatched(twice, watched([posted, { event: "purged", conversation: "c", through: 1 }]));
		expect(again).toEqual(twice);
		expect(again.listed.get("c")).toMatchObject({ unread: 1, mentions: 1 });
	});
});

describe("who is in, where the host shows another member log", () => {
	const people = (state: WorkspaceState, ids: string[], membershipConflict?: boolean) =>
		withAnswer(
			state,
			{
				answer: "people",
				people: ids.map((id) => ({ kind: "person", id, name: id, handle: id })),
				...(membershipConflict === undefined ? {} : { checked: { membershipConflict } }),
			},
			{ read: "people" },
		);

	it("keeps who it names, and says it until the log is read through without that", () => {
		let state = people(workspace(), ["mina", "ray"], false);
		state = people(state, [], true);
		expect([...state.people.keys()]).toEqual(["mina", "ray"]);
		expect(state.membershipConflict).toBe(true);
		// A reading that stopped short shows neither.
		state = people(state, ["mina"]);
		expect(state.membershipConflict).toBe(true);
		expect(people(state, ["mina"], false).membershipConflict).toBe(false);
	});
});

describe("messages that could not be checked", () => {
	const missing = (state: WorkspaceState) => state.timelines.get("c")?.missing;
	const read = (state: WorkspaceState, range: "latest" | { before: number }, at?: number) =>
		withAnswer(
			state,
			{ answer: "messages", messages: [message(5)], more: false, ...(at === undefined ? {} : { missing: at }) },
			{ read: "timeline", conversation: "c", range },
		);

	it("are told by the newest one, until the newest page is read without any", () => {
		const held = read(workspace(), "latest", 4);
		expect(missing(held)).toBe(4);
		expect(missing(read(held, { before: 5 }, 2))).toBe(4);
		expect(missing(read(held, { before: 5 }))).toBe(4);
		expect(missing(read(held, "latest"))).toBeUndefined();
	});

	it("are told by the watch only in the window they would have joined", () => {
		const told = (state: WorkspaceState, thread?: number) =>
			applyWatched(state, { gap: false, events: [], missing: [{ conversation: "c", seq: 9, ...(thread ? { thread } : {}) }] });
		expect(missing(told(workspace()))).toBe(9);
		const thread = withAnswer(
			workspace(),
			{ answer: "messages", messages: [], more: false },
			{ read: "thread", conversation: "c", root: 1, range: "latest" },
		);
		// One that does not reach the newest message: a later read brings what
		// is missing there, at its place.
		const older = withAnswer(
			workspace(),
			{ answer: "messages", messages: [message(3)], more: true },
			{ read: "timeline", conversation: "c", range: { after: 2 } },
		);
		expect(missing(told(older))).toBeUndefined();
		// One before those held: what is above them is still to be read.
		const before = read(workspace(), "latest");
		expect(
			missing(applyWatched(before, { gap: false, events: [], missing: [{ conversation: "c", seq: 4 }] })),
		).toBeUndefined();
		const inThread = told(thread, 1);
		expect(inThread.threads.get(threadKey("c", 1))?.missing).toBe(9);
		expect(missing(inThread)).toBeUndefined();
	});

	it("are gone once the host removed everything up to there", () => {
		const held = read(workspace(), "latest", 4);
		const purged = (through: number) =>
			missing(applyWatched(held, watched([{ event: "purged", conversation: "c", through }])));
		expect(purged(3)).toBe(4);
		expect(purged(4)).toBeUndefined();
	});
});

describe("conversation quiet progress", () => {
	it("updates in place on latest reads, survives earlier paging, and clears when the agent answers", () => {
		const latest = withAnswer(
			workspace(),
			{
				answer: "messages",
				messages: [message(2)],
				progress: { summary: "Checked logs.", updatedAtMs: 2_000, activityAtMs: 2_000 },
				more: true,
			},
			{ read: "timeline", conversation: "c", range: "latest" },
		);
		expect(latest.timelines.get("c")?.progress).toEqual({
			summary: "Checked logs.",
			updatedAtMs: 2_000,
			activityAtMs: 2_000,
		});
		const pagedEarlier = withAnswer(
			latest,
			{ answer: "messages", messages: [message(1)], more: false },
			{ read: "timeline", conversation: "c", range: { before: 2 } },
		);
		expect(pagedEarlier.timelines.get("c")?.progress?.summary).toBe("Checked logs.");
		const updated = withAnswer(
			pagedEarlier,
			{
				answer: "messages",
				messages: [message(2)],
				progress: { summary: "Patching retry loop.", updatedAtMs: 3_000, activityAtMs: 3_000 },
				more: false,
			},
			{ read: "timeline", conversation: "c", range: "latest" },
		);
		expect(updated.timelines.get("c")?.progress?.summary).toBe("Patching retry loop.");
		// Once the agent posts its answer, interim progress clears immediately.
		const answered = applyWatched(
			updated,
			watched([{ event: "posted", message: { ...message(3), author: "prn-agent" } }]),
		);
		expect(answered.timelines.get("c")?.progress).toBeUndefined();
	});
});

describe("withReadMark", () => {
	it("clears what was read, and never moves a mark back", () => {
		const behind = applyWatched(workspace(), watched([{ event: "posted", message: message(3, { mentions: ["mina"] }) }, { event: "posted", message: message(4) }]));
		expect(behind.listed.get("c")).toMatchObject({ unread: 2, mentions: 1 });
		const partway = withReadMark(behind, "c", 3);
		expect(partway.listed.get("c")).toMatchObject({ lastReadSeq: 3, unread: 1, mentions: 1 });
		const caughtUp = withReadMark(partway, "c", 99);
		expect(caughtUp.listed.get("c")).toMatchObject({ lastReadSeq: 4, unread: 0, mentions: 0 });
		expect(withReadMark(caughtUp, "c", 1)).toBe(caughtUp);
	});
});
