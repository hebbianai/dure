import { describe, expect, it } from "vitest";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import {
	newestIsReaders,
	readerMessageUnconfirmed,
	recentAgent,
	recentList,
	type RecentSource,
	recentWaiting,
	staleSources,
} from "@/lib/team/recentConversations";

function row(conversation: string, atMs: number, over: Partial<TeamRecentConversation> = {}): TeamRecentConversation {
	return {
		conversation,
		kind: "dm",
		with: [{ principal: "prn-1", kind: "agent", agentId: "agent-1", name: "Reviewer" }],
		newest: { seq: 1, atMs, author: "prn-1", text: "Done.", files: 0 },
		unread: 0,
		asking: 0,
		lastReadSeq: 1,
		...over,
	};
}

function source(id: string, rows: readonly TeamRecentConversation[], reachable = true): RecentSource {
	return { id, label: id, reachable, readAtMs: 1_000, rows };
}

describe("recentConversations", () => {
	it("lists every computer's conversations, the newest message first", () => {
		const list = recentList([source("laptop", [row("cnv-1", 10), row("cnv-2", 30)]), source("server", [row("cnv-1", 20)])]);
		expect(list.map((each) => [each.source.id, each.row.conversation])).toEqual([
			["laptop", "cnv-2"],
			["server", "cnv-1"],
			["laptop", "cnv-1"],
		]);
		expect(new Set(list.map((each) => each.key)).size).toBe(3);
	});

	it("puts what waits for the person on top, and the newest first among both", () => {
		const list = recentList([
			source("laptop", [row("cnv-new", 90), row("cnv-unread", 10, { unread: 1 }), row("cnv-old", 5)]),
			source("server", [row("cnv-asks", 20, { asking: 1 })]),
		]);
		expect(list.map((each) => each.row.conversation)).toEqual(["cnv-asks", "cnv-unread", "cnv-new", "cnv-old"]);
	});

	it("keeps the order of two messages of the same moment, whichever computer answers first", () => {
		const laptop = source("laptop", [row("cnv-1", 10)]);
		const server = source("server", [row("cnv-9", 10)]);
		const keys = (sources: RecentSource[]) => recentList(sources).map((each) => each.key);
		expect(keys([laptop, server])).toEqual(keys([server, laptop]));
	});

	it("counts a conversation as waiting until its question is answered, not only until it is read", () => {
		const rows = [
			row("cnv-read", 1),
			row("cnv-unread", 2, { unread: 3 }),
			row("cnv-asks", 3, { asking: 1 }),
			row("cnv-both", 4, { unread: 1, asking: 2 }),
		];
		expect(recentWaiting([source("laptop", rows), source("server", [row("cnv-1", 5, { unread: 1 })])])).toBe(4);
	});

	it("names a computer that can't be reached only where old rows of it are shown", () => {
		const gone = source("server", [row("cnv-1", 1)], false);
		expect(staleSources([source("laptop", [row("cnv-2", 2)]), gone, source("empty", [], false)])).toEqual([gone]);
	});

	it("finds the agent a conversation is with", () => {
		expect(recentAgent(row("cnv-1", 1))?.agentId).toBe("agent-1");
		expect(recentAgent(row("cnv-1", 1, { with: [{ principal: "prn-2", kind: "person" }] }))).toBeUndefined();
	});
});

describe("newestIsReaders", () => {
	it("reads the words its agent didn't write as the reader's, since the list never names its reader", () => {
		const theirs = { seq: 2, atMs: 2, author: "prn-reader", text: "Thanks", files: 0 };
		expect(newestIsReaders(row("c", 1))).toBe(false);
		expect(newestIsReaders(row("c", 1, { newest: theirs }))).toBe(true);
		// Nor are the words of anyone else it names.
		const other = { principal: "prn-2", kind: "person" } as const;
		expect(newestIsReaders(row("c", 1, { with: [...row("c", 1).with, other], newest: { ...theirs, author: "prn-2" } }))).toBe(false);
		// Without its agent named, nothing is taken for the reader's.
		expect(newestIsReaders(row("c", 1, { with: [], newest: theirs }))).toBe(false);
	});
});

describe("readerMessageUnconfirmed", () => {
	const mine = { seq: 2, atMs: 2, author: "prn-reader", text: "Do it", files: 0 };

	it("says so only where the backend does, and never of an agent that was removed (#4301)", () => {
		expect(readerMessageUnconfirmed(row("c", 1, { newest: mine }))).toBe(false);
		expect(readerMessageUnconfirmed(row("c", 1, { newest: mine, messagesUnconfirmed: true }))).toBe(true);
		const removed = [{ ...row("c", 1).with[0], here: false }];
		expect(readerMessageUnconfirmed(row("c", 1, { newest: mine, messagesUnconfirmed: true, with: removed }))).toBe(false);
	});

	it("is not unread words or an open question: the list of what agents say counts it no differently", () => {
		const lost = row("c", 1, { newest: mine, messagesUnconfirmed: true });
		expect(recentWaiting([source("a", [lost])])).toBe(0);
	});
});
