import { describe, expect, it } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { type ListAgent, RESTING_SHOWN, workConversationList } from "@/lib/work/conversationList";

const agent = (id: string, more: Partial<ListAgent> = {}): ListAgent => ({
	id,
	profile: "local",
	managed: false,
	needsPerson: false,
	ended: false,
	...more,
});

const direct = (
	agentId: string,
	atMs: number,
	more: Partial<DirectConversation> & { profile?: string } = {},
): DirectConversation => {
	const { profile = "local", ...rest } = more;
	return {
		conversation: `dm-${agentId}`,
		kind: "dm",
		with: [
			{ principal: "p-person", kind: "person" },
			{ principal: `p-${agentId}`, kind: "agent", agentId },
		],
		newest: { seq: 1, atMs, author: `p-${agentId}`, text: "hello", files: 0 },
		unread: 0,
		lastReadSeq: 1,
		key: `${profile} dm-${agentId}`,
		source: { profile },
		notSent: false,
		...rest,
	};
};

const keys = (list: ReturnType<typeof workConversationList>) => list.rows.map((row) => row.key);

describe("workConversationList", () => {
	it("puts what waits for the person first, then the newest words, then agents that said nothing yet", () => {
		const list = workConversationList(
			[agent("quiet-1"), agent("old"), agent("asks"), agent("new"), agent("quiet-2"), agent("blocked", { needsPerson: true })],
			[direct("old", 100), direct("asks", 50, { asking: 1, lastReadSeq: 1 }), direct("new", 300)],
		);
		expect(keys(list)).toEqual([
			"local\nasks",
			"local\nblocked",
			"local\nnew",
			"local\nold",
			"local\nquiet-1",
			"local\nquiet-2",
		]);
		expect(list.rows.map((row) => row.waits)).toEqual([true, true, false, false, false, false]);
	});

	it("counts an unread word as waiting", () => {
		const list = workConversationList([agent("a"), agent("b")], [direct("a", 300), direct("b", 100, { unread: 2 })]);
		expect(keys(list)).toEqual(["local\nb", "local\na"]);
	});

	it("leaves out a managed or ended agent until it speaks to the person or needs them", () => {
		const list = workConversationList(
			[
				agent("lead"),
				agent("silent-worker", { managed: true }),
				agent("speaking-worker", { managed: true }),
				agent("stuck-worker", { managed: true, needsPerson: true }),
				agent("ended-silent", { ended: true }),
				agent("ended-spoke", { ended: true }),
			],
			[direct("speaking-worker", 10), direct("ended-spoke", 5)],
		);
		expect(keys(list)).toEqual([
			"local\nstuck-worker",
			"local\nspeaking-worker",
			"local\nended-spoke",
			"local\nlead",
		]);
	});

	it("tells agents with the same id on two computers apart", () => {
		const list = workConversationList(
			[agent("same"), agent("same", { profile: "server" })],
			[direct("same", 100, { profile: "server" }), direct("same", 50)],
		);
		expect(list.rows.map((row) => [row.key, row.direct?.source.profile])).toEqual([
			["server\nsame", "server"],
			["local\nsame", "local"],
		]);
	});

	it("keeps a conversation whose agent this app doesn't list", () => {
		const list = workConversationList([agent("here")], [direct("gone", 100)]);
		expect(list.rows.map((row) => [row.key, row.agent?.id, row.direct?.conversation])).toEqual([
			["local dm-gone", undefined, "dm-gone"],
			["local\nhere", "here", undefined],
		]);
	});

	it("shows everything that waits, and a few more before Show all", () => {
		const agents = Array.from({ length: RESTING_SHOWN + 5 }, (_, index) => agent(`a${index}`));
		const waiting = [agent("w1", { needsPerson: true }), agent("w2", { needsPerson: true })];
		const list = workConversationList([...agents, ...waiting], []);
		expect(list.rows).toHaveLength(RESTING_SHOWN + 7);
		expect(list.shown).toBe(RESTING_SHOWN + 2);
		expect(workConversationList([agent("only")], []).shown).toBe(1);
	});
});
