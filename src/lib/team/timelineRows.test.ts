import { describe, expect, it } from "vitest";
import type { TeamMessage, TeamMilestone } from "@/lib/team/teamModel";
import { timelineRows } from "@/lib/team/timelineRows";

const DAY = new Date(2026, 11, 8, 9, 0).getTime();
const MINUTE = 60_000;

function message(
	seq: number,
	author: string,
	at: number,
	extra: Partial<TeamMessage> = {},
): TeamMessage {
	return {
		id: `m${seq}`,
		conversation: "c1",
		seq,
		author,
		body: `message ${seq}`,
		mentions: [],
		clientId: `client-${seq}`,
		createdAtMs: at,
		replies: 0,
		...extra,
	};
}

function milestone(id: string, at: number, threadRoot?: number): TeamMilestone {
	return {
		id,
		agent: "theo",
		kind: "agent.started",
		atMs: at,
		evidence: "observed",
		conversation: "c1",
		...(threadRoot === undefined ? {} : { threadRoot }),
		fields: {},
	};
}

const shape = (rows: ReturnType<typeof timelineRows>) =>
	rows.map((row) =>
		row.kind === "message"
			? `${row.message.seq}${row.grouped ? "+" : ""}${row.thread ? `(${row.thread.replies}:${row.thread.repliers.join(",")})` : ""}`
			: row.kind === "milestone"
				? `milestone:${row.milestone.id}`
				: row.kind,
	);

describe("timelineRows", () => {
	it("groups an author's messages and starts a day line per day", () => {
		const rows = timelineRows(
			[
				message(1, "mina", DAY),
				message(2, "mina", DAY + MINUTE),
				message(3, "mina", DAY + 10 * MINUTE),
				message(4, "ray", DAY + 11 * MINUTE),
				message(5, "ray", DAY + 24 * 60 * MINUTE),
			],
			[],
			{ kind: "conversation", lastReadSeq: 5, viewer: "mina" },
		);
		expect(shape(rows)).toEqual(["day", "1", "2+", "3", "4", "day", "5"]);
	});

	it("puts the new line before the first unread message someone else wrote", () => {
		const rows = timelineRows(
			[
				message(1, "ray", DAY),
				message(2, "mina", DAY + MINUTE),
				message(3, "ray", DAY + 2 * MINUTE),
			],
			[],
			{ kind: "conversation", lastReadSeq: 1, viewer: "mina" },
		);
		expect(shape(rows)).toEqual(["day", "1", "2", "unread", "3"]);
	});

	it("keeps replies and thread milestones in the thread, and summarizes them", () => {
		const messages = [
			message(1, "mina", DAY, { replies: 3 }),
			message(2, "theo", DAY + MINUTE, { threadRoot: 1 }),
			message(3, "ray", DAY + 2 * MINUTE, { threadRoot: 1 }),
			message(4, "theo", DAY + 3 * MINUTE, { threadRoot: 1 }),
			message(5, "ray", DAY + 4 * MINUTE),
		];
		const milestones = [
			milestone("started", DAY + MINUTE + 1, 1),
			milestone("free", DAY + 5 * MINUTE),
		];
		expect(
			shape(
				timelineRows(messages, milestones, {
					kind: "conversation",
					lastReadSeq: 5,
					viewer: "mina",
				}),
			),
		).toEqual(["day", "1(3:theo,ray)", "5", "milestone:free"]);
		expect(
			shape(timelineRows(messages, milestones, { kind: "thread", root: 1 })),
		).toEqual(["1", "replies", "2", "milestone:started", "3", "4"]);
	});

	it("never groups after a deleted message or into a question", () => {
		const rows = timelineRows(
			[
				message(1, "theo", DAY, { deletedAtMs: DAY, body: "" }),
				message(2, "theo", DAY + MINUTE),
				message(3, "theo", DAY + 2 * MINUTE, {
					ask: {
						response: {
							kind: "select",
							options: [{ id: "a", label: "A" }],
							minSelections: 1,
							maxSelections: 1,
						},
						state: "open",
					},
				}),
			],
			[],
			{ kind: "conversation", lastReadSeq: 3, viewer: "mina" },
		);
		expect(shape(rows)).toEqual(["day", "1", "2", "3"]);
	});
});

describe("timelineRows and a message the host says was removed", () => {
	it("joins no author's run, and the next message starts its own", () => {
		const rows = timelineRows(
			[
				message(1, "mina", DAY),
				message(2, "mina", DAY + MINUTE, { body: "", deletedAtMs: DAY, shownAs: "removed" }),
				message(3, "mina", DAY + 2 * MINUTE),
			],
			[],
			{ kind: "conversation", lastReadSeq: 3, viewer: "mina" },
		);
		expect(shape(rows)).toEqual(["day", "1", "2", "3"]);
	});

	it("names no one and says no time in its thread's summary", () => {
		const rows = timelineRows(
			[
				message(1, "mina", DAY, { replies: 2 }),
				message(2, "ray", DAY + MINUTE, { threadRoot: 1 }),
				message(3, "zed", DAY + 2 * MINUTE, { threadRoot: 1, body: "", deletedAtMs: DAY, shownAs: "removed" }),
			],
			[],
			{ kind: "conversation", lastReadSeq: 3, viewer: "mina" },
		);
		const root = rows.find((row) => row.kind === "message" && row.message.seq === 1);
		expect(root?.kind === "message" && root.thread).toEqual({ replies: 2, repliers: ["ray"], lastReplyAtMs: DAY + MINUTE });
	});
});

describe("timelineRows and newer versions", () => {
	const scope = { kind: "conversation", lastReadSeq: 0, viewer: "ray" } as const;
	const versions = [
		message(1, "theo", DAY, { replacedBy: 3 }),
		message(2, "theo", DAY + MINUTE),
		message(3, "theo", DAY + 2 * MINUTE, { replaces: { first: 1 } }),
	];

	it("shows the newest where it was sent, with the earlier one under it", () => {
		const rows = timelineRows(versions, [], scope);
		expect(shape(rows)).toEqual(["day", "unread", "2", "3+"]);
		expect(rows[3]).toMatchObject({ versions: { messages: [{ seq: 1 }], partial: false } });
	});

	it("keeps an answered one in its place", () => {
		const answer = message(4, "ray", DAY + 3 * MINUTE, { answers: { seq: 1 } });
		const rows = timelineRows([...versions, answer], [], { ...scope, lastReadSeq: 9 });
		expect(shape(rows)).toEqual(["day", "1", "2+", "3+", "4"]);
		expect(rows[1]).toMatchObject({ newer: 3 });
	});
});

describe("timelineRows in a thread", () => {
	it("marks a day only for a reply on a later day than its root", () => {
		const rows = timelineRows(
			[
				message(1, "mina", DAY, { replies: 2 }),
				message(2, "ray", DAY + MINUTE, { threadRoot: 1 }),
				message(3, "ray", DAY + 24 * 60 * MINUTE, { threadRoot: 1 }),
			],
			[],
			{ kind: "thread", root: 1 },
		);
		expect(shape(rows)).toEqual(["1", "replies", "2", "day", "3"]);
	});
});

describe("timelineRows and milestone kinds", () => {
	it("leaves out a kind this build does not know, so it splits no run", () => {
		const rows = timelineRows(
			[message(1, "mina", DAY), message(2, "mina", DAY + 2 * MINUTE)],
			[{ ...milestone("future", DAY + MINUTE), kind: "agent.dreamed" }],
			{ kind: "conversation", lastReadSeq: 2, viewer: "mina" },
		);
		expect(shape(rows)).toEqual(["day", "1", "2+"]);
	});

	it("says once where the newest message that could not be checked would be", () => {
		const messages = [message(3, "ray", DAY), message(4, "ray", DAY + MINUTE), message(7, "ray", DAY + 2 * MINUTE)];
		const scope = { kind: "conversation", lastReadSeq: 9, viewer: "mina" } as const;
		expect(shape(timelineRows(messages, [], scope, 5))).toEqual(["day", "3", "4+", "missing", "7"]);
		expect(shape(timelineRows(messages, [], scope, 8))).toEqual(["day", "3", "4+", "7+", "missing"]);
		expect(shape(timelineRows([], [], scope, 8))).toEqual(["missing"]);
		// It came to show since.
		expect(shape(timelineRows(messages, [], scope, 4))).toEqual(["day", "3", "4+", "7+"]);
	});
});
