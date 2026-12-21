import { type RecentSource, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { describe, expect, it, vi } from "vitest";
import { agentWay, leadingTalk, type StartedTalk, startedTalk } from "./homeListing";
import type { HomeRow } from "./homeProjection";

/** An agent as home lists it. */
const listed = (name: string, ready = true, displayState = "working") =>
	({
		agentId: `agent-${name}`,
		provider: "claude",
		projectName: "dure",
		displayState,
		row: {
			source: {
				kind: "hub",
				hubId: "hub-1",
				reachable: true,
				session: { session_id: name, ready, provider_id: "claude", lifecycle: "running" },
			},
		},
	}) as unknown as HomeRow;

describe("the way from a conversation to its agent", () => {
	it("is found only where the agent's session opens", () => {
		const open = vi.fn();
		const way = agentWay([listed("login")], "agent-login", open);
		expect(way.project).toBe("dure");
		way.open?.();
		expect(open).toHaveBeenCalledTimes(1);
		expect(agentWay([listed("login", false, "exited")], "agent-login", open).open).toBeUndefined();
		expect(agentWay([], "agent-login", open)).toEqual({});
	});

	it("tells whether the agent works now, as its row's mark says", () => {
		expect(agentWay([listed("login")], "agent-login", vi.fn()).works).toBe(true);
		expect(agentWay([listed("login", true, "waiting")], "agent-login", vi.fn()).works).toBeUndefined();
		expect(agentWay([listed("login", false, "exited")], "agent-login", vi.fn()).works).toBeUndefined();
	});
});

describe("the conversation just started from New (#3125)", () => {
	const ME = "prn-me";
	/** The computer's conversations: each with `id`'s agent, its newest word
	 * number `seq` by `author`. */
	const said = (...rows: readonly (readonly [id: string, seq: number, author: string])[]): RecentSource[] => [
		{
			id: "hub-1",
			label: "Alpha Mac",
			reachable: true,
			readAtMs: 0,
			rows: rows.map(
				([id, seq, author]) =>
					({
						conversation: `cnv-${id}`,
						kind: "dm",
						with: [{ principal: `prn-${id}`, kind: "agent", agentId: `agent-${id}`, name: id }],
						newest: { seq, atMs: seq, author, text: "", files: 0 },
						unread: 0,
						lastReadSeq: seq,
					}) as TeamRecentConversation,
			),
		},
	];
	const key = (id: string) => recentKey("hub-1", `cnv-${id}`);
	const open = (id: string) => ({ talk: key(id) });
	/** `new` started over the open conversation `old`, with the person's first words. */
	const fresh = () => startedTalk(key("new"), open("old"), said(["new", 1, ME], ["old", 7, "prn-old"]));
	/** What leads after each step, by its key. */
	const through = (started: StartedTalk | undefined, steps: readonly Parameters<typeof leadingTalk>[]) =>
		steps.map(([, at, heard]) => {
			started = leadingTalk(started, at, heard);
			return started?.key;
		});
	const unanswered = said(["new", 1, ME], ["old", 7, "prn-old"]);

	it("leads Work until its agent first answers, and not again after", () => {
		expect(
			through(fresh(), [
				// Before the app has it open, and while it is.
				[undefined, open("old"), unanswered],
				[undefined, open("new"), unanswered],
				// Another agent's words, and more of the person's own, end nothing.
				[undefined, open("new"), said(["new", 2, ME], ["old", 8, "prn-old"])],
				[undefined, open("new"), said(["new", 3, "prn-new"], ["old", 8, "prn-old"])],
				[undefined, open("new"), said(["new", 4, ME], ["old", 8, "prn-old"])],
			]),
		).toEqual([key("new"), key("new"), key("new"), undefined, undefined]);
	});

	it("leads Work until the person opens another conversation, and not again when they come back", () => {
		expect(
			through(fresh(), [
				[undefined, open("new"), unanswered],
				[undefined, open("old"), unanswered],
				[undefined, open("new"), unanswered],
			]),
		).toEqual([key("new"), undefined, undefined]);
		// Another one opened before this phone drew the list with it open.
		expect(through(fresh(), [[undefined, open("third"), unanswered]])).toEqual([undefined]);
		// An agent's own session counts as another conversation.
		expect(
			through(fresh(), [
				[undefined, open("new"), unanswered],
				[undefined, { hubId: "hub-1", sessionId: "s-1" }, unanswered],
			]),
		).toEqual([key("new"), undefined]);
	});

	it("leads while no other conversation was opened, with none open when it started too", () => {
		const alone = startedTalk(key("new"), undefined, unanswered);
		expect(through(alone, [[undefined, undefined, unanswered], [undefined, open("new"), unanswered]])).toEqual([
			key("new"),
			key("new"),
		]);
		// One its computer doesn't list yet reads as not answered.
		expect(leadingTalk(startedTalk(key("new"), undefined, []), undefined, [])?.key).toBe(key("new"));
		expect(leadingTalk(undefined, open("new"), unanswered)).toBeUndefined();
	});
});
