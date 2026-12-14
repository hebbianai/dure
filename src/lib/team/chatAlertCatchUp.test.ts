import { describe, expect, it } from "vitest";
import {
	CAUGHT_UP_PAGE,
	catchUpPlan,
	caughtUpAlerts,
	MAX_CAUGHT_UP,
	newestMarks,
} from "@/lib/team/chatAlertCatchUp";
import type { TeamAnswer } from "@/lib/team/client/contract";
import {
	emptyWorkspace,
	withAnswer,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamMessage } from "@/lib/team/teamModel";

type Item = Extract<TeamAnswer, { answer: "conversations" }>["items"][number];

const dm = (
	id: string,
	lastSeq: number,
	read: number,
	extra: Partial<Item> = {},
): Item => ({
	conversation: {
		id,
		kind: "dm",
		visibility: "private",
		parties: ["mina", "ray"],
		lastSeq,
	},
	lastReadSeq: read,
	unread: lastSeq - read,
	mentions: 0,
	...extra,
});

const channel = (
	id: string,
	lastSeq: number,
	read: number,
	mentions: number,
	extra: Partial<Item> = {},
): Item => ({
	conversation: { id, kind: "channel", visibility: "open", name: id, lastSeq },
	lastReadSeq: read,
	unread: lastSeq - read,
	mentions,
	...extra,
});

function listed(...items: Item[]): WorkspaceState {
	return withAnswer(
		emptyWorkspace({ id: "studio", principal: "mina" }),
		{ answer: "conversations", items },
		{ read: "conversations", replace: true },
	);
}

const message = (
	seq: number,
	extra: Partial<TeamMessage> = {},
): TeamMessage => ({
	id: `m${seq}`,
	conversation: "dm-ray",
	seq,
	author: "ray",
	body: `message ${seq}`,
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "signed",
	...extra,
});

describe("catchUpPlan", () => {
	it("reads past the higher of the mark and the read position, where something waits for the person", () => {
		const state = listed(
			dm("dm-ray", 9, 3),
			dm("dm-zoe", 9, 6),
			dm("dm-new", 4, 1),
			dm("dm-done", 5, 0),
			channel("design", 12, 2, 1),
			channel("random", 12, 2, 0),
		);
		const marks = new Map([
			["dm-ray", 5],
			["dm-zoe", 2],
			["dm-done", 5],
			["design", 8],
			["random", 8],
		]);
		expect(catchUpPlan(state, marks, 0)).toEqual({
			reads: [
				{ conversation: "dm-ray", after: 5 },
				{ conversation: "dm-zoe", after: 6 },
				// Joined or made while the app was closed: from where it was read.
				{ conversation: "dm-new", after: 1 },
				{ conversation: "design", after: 8 },
			],
			rest: { messages: 0, conversations: 0 },
		});
	});

	it("passes over what the person chose not to be alerted for", () => {
		const state = listed(
			dm("dm-ray", 9, 3, { notifications: { level: "none" } }),
			channel("design", 9, 3, 2, { notifications: { level: "none" } }),
			channel("muted", 9, 3, 2, {
				notifications: { level: "all", mutedUntilMs: 100 },
			}),
		);
		expect(catchUpPlan(state, new Map(), 50).reads).toEqual([]);
		expect(catchUpPlan(state, new Map(), 100).reads).toEqual([
			{ conversation: "muted", after: 3 },
		]);
	});

	it("reads so many conversations and counts the rest from the list", () => {
		const items = Array.from({ length: MAX_CAUGHT_UP + 2 }, (_, index) =>
			dm(`dm-${index}`, 10, 4),
		);
		const plan = catchUpPlan(listed(...items), new Map(), 0);
		expect(plan.reads).toHaveLength(MAX_CAUGHT_UP);
		expect(plan.reads[0]).toEqual({ conversation: "dm-0", after: 4 });
		// Six each, past the read position.
		expect(plan.rest).toEqual({ messages: 12, conversations: 2 });
		expect(CAUGHT_UP_PAGE).toBeGreaterThan(0);
	});
});

describe("caughtUpAlerts", () => {
	it("alerts what came past the mark, by the live rule", () => {
		const state = listed(dm("dm-ray", 9, 3), channel("design", 9, 0, 1));
		expect(
			caughtUpAlerts(
				[
					message(4),
					message(5),
					message(6, { author: "mina" }),
					message(7, { deletedAtMs: 1, body: "" }),
					message(8, { shownAs: "removed" }),
					message(9),
				],
				4,
				state,
				0,
			).map((alert) => alert.seq),
		).toEqual([5, 9]);
		expect(
			caughtUpAlerts(
				[
					message(3, { conversation: "design", mentions: ["mina"] }),
					message(4, { conversation: "design" }),
				],
				0,
				state,
				0,
			),
		).toMatchObject([{ seq: 3, reason: "mention", channel: "design" }]);
	});
});

describe("newestMarks", () => {
	it("marks each conversation at its newest message", () => {
		expect(
			newestMarks(listed(dm("dm-ray", 9, 3), channel("design", 4, 0, 0))),
		).toEqual(
			new Map([
				["dm-ray", 9],
				["design", 4],
			]),
		);
	});
});
