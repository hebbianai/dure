import {
	retireFirstStartHints,
	seenFirstStartHints,
} from "./firstStartHistory";
import { describe, expect, it } from "vitest";
import {
	completedFirstStartHints,
	firstConversationFacts,
	firstStartOffer,
	type FirstStartFacts,
} from "./firstStartHints";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { TeamMessage } from "@/lib/team/teamModel";

const row: DirectConversation = {
	key: "backend\nconversation",
	source: { profile: "backend" },
	conversation: "conversation",
	kind: "dm",
	with: [{ principal: "agent", kind: "agent", agentId: "agent-id" }],
	newest: {
		seq: 2,
		atMs: 1,
		author: "agent",
		text: "Should I fix the slow fixture first?",
		files: 0,
	},
	unread: 1,
	lastReadSeq: 1,
	notSent: false,
};
const message = (
	seq: number,
	author: string,
	patch: Partial<TeamMessage> = {},
): TeamMessage => ({
	id: `message-${seq}`,
	conversation: row.conversation,
	seq,
	author,
	body: "words",
	mentions: [],
	clientId: seq === 1 ? "start-operation" : `reply-${seq}`,
	createdAtMs: seq,
	replies: 0,
	...patch,
});
const empty: FirstStartFacts = {
	read: true,
	hasAgents: false,
	started: false,
	rows: [],
};
const outside = {
	newOpen: false,
	conversations: ["another-backend\nanother-conversation"],
};
const answered: FirstStartFacts = {
	...empty,
	hasAgents: true,
	rows: [{ row, facts: { answered: true, replied: false } }],
};

describe("first-start presentation history", () => {
	it("respects a legacy dismissal after an older client drops the field", () => {
		const prefs = retireFirstStartHints({}, ["new"]);
		expect(prefs.onboardingDismissed).toBe(true);
		expect(seenFirstStartHints(prefs)).toEqual(["new"]);
		expect(
			seenFirstStartHints({ onboardingDismissed: prefs.onboardingDismissed }),
		).toEqual(["new", "reply", "phone"]);
	});
	it("ignores unknown values and keeps an explicitly initialized fresh sequence", () => {
		expect(
			seenFirstStartHints({ firstStartHintsSeen: ["future", "new", 3, "new"] }),
		).toEqual(["new"]);
		expect(
			seenFirstStartHints({
				firstStartHintsSeen: [],
				onboardingDismissed: true,
			}),
		).toEqual([]);
	});
	it("does not turn a dismissal into completion of the underlying action", () => {
		expect(
			firstStartOffer({ ...empty, phone: false }, ["new"], outside),
		).toBeUndefined();
		expect(
			firstStartOffer({ ...answered, phone: false }, ["new", "reply"], outside),
		).toBeUndefined();
		expect(
			retireFirstStartHints({ firstStartHintsSeen: ["phone"] }, [
				"new",
				"reply",
			]).firstStartHintsSeen,
		).toEqual(["new", "reply", "phone"]);
	});
});

describe("the next action from authoritative facts", () => {
	it("offers New only after a complete empty read and outside the New view", () => {
		expect(firstStartOffer(empty, [], outside)).toEqual({ id: "new" });
		for (const facts of [
			{ ...empty, read: false },
			{ ...empty, hasAgents: true },
		])
			expect(firstStartOffer(facts, [], outside)).toBeUndefined();
		expect(firstStartOffer(empty, [], { newOpen: true })).toBeUndefined();
	});
	it("offers Reply for an answered unreplied conversation outside the open view, preferring unread", () => {
		const readRow: DirectConversation = {
			...row,
			key: "backend\nwatched-conversation",
			conversation: "watched-conversation",
			unread: 0,
			lastReadSeq: 2,
		};
		expect(firstStartOffer(answered, [], outside)).toEqual({
			id: "reply",
			row,
		});
		expect(
			firstStartOffer(answered, [], {
				newOpen: false,
				conversations: [row.key],
			}),
		).toBeUndefined();
		// A newcomer who watched their first agent answer (unread === 0) still
		// gets Reply once they leave that conversation without replying.
		expect(
			firstStartOffer(
				{
					...answered,
					rows: [
						{
							row: readRow,
							facts: { answered: true, replied: false },
						},
					],
				},
				[],
				outside,
			),
		).toEqual({ id: "reply", row: readRow });
		// When both a read and an unread answer exist, prefer the unread one.
		expect(
			firstStartOffer(
				{
					...answered,
					rows: [
						{ row: readRow, facts: { answered: true, replied: false } },
						{ row, facts: { answered: true, replied: false } },
					],
				},
				[],
				outside,
			),
		).toEqual({ id: "reply", row });
	});
	it("does not infer an absent reply from an incomplete or failed history read", () => {
		expect(
			firstStartOffer(
				{ ...answered, rows: [{ row, facts: { answered: true } }] },
				[],
				outside,
			),
		).toBeUndefined();
		expect(
			firstStartOffer({ ...answered, read: false }, [], outside),
		).toBeUndefined();
	});
	it("offers Phone only after a real follow-up and a confirmed absence of a connected phone", () => {
		const replied = {
			...answered,
			rows: [{ row, facts: { answered: true, replied: true } }],
		};
		expect(firstStartOffer({ ...replied, phone: false }, [], outside)).toEqual({
			id: "phone",
		});
		for (const phone of [true, undefined])
			expect(
				firstStartOffer({ ...replied, phone }, [], outside),
			).toBeUndefined();
		expect(completedFirstStartHints({ ...replied, phone: true })).toEqual([
			"new",
			"reply",
			"phone",
		]);
	});
	it("does not count a held start note or repeated person-only notes as a reply", () => {
		expect(
			firstConversationFacts(
				row,
				{ messages: [message(1, "person")], more: false },
				"person",
			),
		).toEqual({ answered: false, replied: false });
		expect(
			firstConversationFacts(
				row,
				{ messages: [message(1, "person"), message(2, "person")], more: false },
				"person",
			),
		).toEqual({ answered: false, replied: false });
	});
	it("finds a person follow-up after the agent, including after a long unread prefix", () => {
		expect(
			firstConversationFacts(
				row,
				{
					messages: [
						message(1, "person"),
						message(2, "agent"),
						message(3, "person"),
					],
					more: false,
				},
				"person",
			),
		).toEqual({ answered: true, replied: true });
		expect(
			firstConversationFacts(
				row,
				{
					messages: [message(101, "agent"), message(102, "person")],
					more: true,
				},
				"person",
			),
		).toEqual({ answered: true, replied: true });
	});
	it("does not count a removed message as completion", () => {
		const page = [
			message(1, "person"),
			message(2, "agent"),
			message(3, "person", { deletedAtMs: 4 }),
		];
		expect(
			firstConversationFacts(row, { messages: page, more: false }, "person"),
		).toEqual({ answered: true, replied: false });
		expect(
			firstConversationFacts(
				row,
				{ messages: page.slice(1), more: false },
				"person",
			),
		).toEqual({ answered: true });
	});
});
