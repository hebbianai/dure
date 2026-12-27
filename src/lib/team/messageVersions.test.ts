import { describe, expect, it } from "vitest";
import { messageVersions, replacedMessages } from "@/lib/team/messageVersions";
import type { TeamMessage } from "@/lib/team/teamModel";

const said = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: `m${seq}`,
	conversation: "c1",
	seq,
	author: "agent",
	body: `message ${seq}`,
	mentions: [],
	clientId: `client-${seq}`,
	createdAtMs: seq * 1_000,
	replies: 0,
	...extra,
});
const mine = (seq: number, extra: Partial<TeamMessage> = {}) => said(seq, { author: "me", ...extra });
const first = (seq: number, replacedBy: number) => said(seq, { replacedBy });
const later = (seq: number, of: number, extra: Partial<TeamMessage> = {}) => said(seq, { replaces: { first: of }, ...extra });

const shown = (messages: readonly TeamMessage[]) => {
	const { under, folded, newer } = messageVersions(messages, "me");
	return {
		under: Object.fromEntries([...under].map(([seq, { messages: each, partial, stays }]) => [seq, [each.map((m) => m.seq), partial, ...(stays ? [stays] : [])]])),
		folded: [...folded],
		newer: Object.fromEntries(newer),
	};
};

describe("the versions of a message", () => {
	it("folds every earlier one under the newest, oldest first, and leaves other messages alone", () => {
		expect(shown([first(1, 2), later(2, 1, { replacedBy: 4 }), said(3), later(4, 1)])).toEqual({
			under: { 4: [[1, 2], false] },
			folded: [1, 2],
			newer: {},
		});
		expect(shown([said(1), mine(2), said(3)])).toEqual({ under: {}, folded: [], newer: {} });
	});

	it("keeps two files' versions apart", () => {
		expect(shown([first(1, 3), first(2, 4), later(3, 1), later(4, 2)]).under).toEqual({ 3: [[1], false], 4: [[2], false] });
	});

	it("leaves one the person answered where it is, and says which is newer", () => {
		// They wrote while 2 was the newest: that is about 2, not about 1.
		expect(shown([first(1, 2), later(2, 1, { replacedBy: 4 }), mine(3), later(4, 1)])).toEqual({
			under: { 4: [[1], false, 2] },
			folded: [1],
			newer: { 2: 4 },
		});
		// Quoted later, or replied to in its thread.
		expect(shown([first(1, 2), later(2, 1), mine(3, { answers: { seq: 1 } })])).toEqual({ under: { 2: [[], false, 1] }, folded: [], newer: { 1: 2 } });
		expect(shown([said(1, { replacedBy: 2, replies: 1 }), later(2, 1)]).newer).toEqual({ 1: 2 });
	});

	it("knows a newer version before it is told what that one replaced", () => {
		expect(shown([said(1), later(2, 1)])).toEqual({ under: { 2: [[1], false] }, folded: [1], newer: {} });
		// The newest was deleted, and 2 still names it.
		const deleted = [first(1, 2), later(2, 1, { replacedBy: 3 }), later(3, 1, { deletedAtMs: 9 })];
		expect(shown(deleted).under).toEqual({ 2: [[1], false] });
		expect([...replacedMessages(deleted)]).toEqual([1]);
		expect([...replacedMessages([said(1), later(2, 1), said(3)])]).toEqual([1]);
	});

	it("counts no deleted one, and folds nothing under one", () => {
		expect(shown([first(1, 2), later(2, 1, { replacedBy: 3, deletedAtMs: 9 }), later(3, 1)]).under).toEqual({ 3: [[1], false] });
		// The newest was deleted: the backend made the one before it newest again.
		expect(shown([first(1, 2), later(2, 1), later(3, 1, { deletedAtMs: 9 })]).under).toEqual({ 2: [[1], false] });
	});

	it("says that older ones may come with earlier messages", () => {
		expect(shown([said(7), later(8, 2)]).under).toEqual({ 8: [[], true] });
		expect(shown([later(7, 2, { replacedBy: 8 }), later(8, 2)]).under).toEqual({ 8: [[7], true] });
	});
});
