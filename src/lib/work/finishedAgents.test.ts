import { describe, expect, it, vi } from "vitest";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import {
	cleanupFinishedAgents,
	collectActiveLeadKeys,
	isFinishedWorkRow,
	removableFinishedAgentIds,
} from "@/lib/work/finishedAgents";
import { changeRow, noChoices } from "@/lib/work/workSections";

function makeRow(
	id: string,
	options: {
		session?: "live" | "unreached" | "ended";
		pinned?: number;
		waits?: boolean;
		needsPerson?: boolean;
		lead?: string;
		unread?: number;
		newestAuthor?: string;
		asking?: number;
		notSent?: boolean;
		withDirect?: boolean;
	} = {},
): WorkConversationRow {
	const hasDirect =
		options.withDirect ??
		(options.unread !== undefined ||
			options.newestAuthor !== undefined ||
			options.asking !== undefined ||
			options.notSent !== undefined);
	return {
		key: `local\n${id}`,
		waits: options.waits ?? false,
		agent: {
			id,
			profile: "local",
			managed: options.lead !== undefined,
			...(options.lead ? { lead: `local\n${options.lead}` } : {}),
			leads: false,
			needsPerson: options.needsPerson ?? false,
			session: options.session ?? "ended",
			...(options.pinned !== undefined ? { pinned: options.pinned } : {}),
		},
		...(hasDirect
			? {
					atMs: 1_000,
					direct: {
						key: `local dm-${id}`,
						conversation: `dm-${id}`,
						kind: "dm",
						with: [
							{ principal: `agent-${id}`, kind: "agent", agentId: id, name: id },
						],
						newest: {
							seq: 2,
							atMs: 1_000,
							author: options.newestAuthor ?? `agent-${id}`,
							text: "Done",
							files: 0,
						},
						unread: options.unread ?? 0,
						lastReadSeq: 2,
						...(options.asking ? { asking: options.asking } : {}),
						...(options.notSent ? { notSent: options.notSent } : {}),
						source: { profile: "local" },
					},
				}
			: {}),
	};
}

describe("finishedAgents", () => {
	it("classifies ended idle agents with no pending person wait as finished", () => {
		const endedQuiet = makeRow("quiet", { session: "ended" });
		const endedReplied = makeRow("replied", {
			session: "ended",
			withDirect: true,
		});
		const live = makeRow("live", { session: "live" });
		const unreached = makeRow("unreached", { session: "unreached" });

		const rows = [endedQuiet, endedReplied, live, unreached];
		const leads = collectActiveLeadKeys(rows, noChoices, {});

		expect(isFinishedWorkRow(endedQuiet, noChoices, {}, leads)).toBe(true);
		expect(isFinishedWorkRow(endedReplied, noChoices, {}, leads)).toBe(true);
		expect(isFinishedWorkRow(live, noChoices, {}, leads)).toBe(false);
		expect(isFinishedWorkRow(unreached, noChoices, {}, leads)).toBe(false);
	});

	it("lets an ended agent finish after the person withdraws their last message", () => {
		const row = makeRow("removed", { newestAuthor: "person-me" });
		const withdrawn = { ...row, direct: { ...row.direct!, messagesWithdrawn: true as const } };
		expect(isFinishedWorkRow(withdrawn, noChoices, {}, new Set())).toBe(true);
	});

	it("never classifies pinned, urgent, unread, sectioned, waiting-on-person, or active-lead agents as finished", () => {
		const pinned = makeRow("pinned", { pinned: 0 });
		const waits = makeRow("waits", { waits: true });
		const needsPerson = makeRow("unexpected", { needsPerson: true });
		const unread = makeRow("unread", { unread: 1 });
		const personLast = makeRow("person-last", { newestAuthor: "person-me" });
		const notSent = makeRow("not-sent", { notSent: true });
		const sectioned = makeRow("sectioned");
		const markedUnread = makeRow("marked");
		const working = makeRow("working");
		const lead = makeRow("lead");
		const activeChild = makeRow("child", { session: "live", lead: "lead" });

		let choices = changeRow(noChoices, sectioned, {
			operation: "move",
			section: "Release",
		});
		choices = changeRow(choices, markedUnread, {
			operation: "unread",
		});
		const displayStates = { working: "working" as const };
		const rows = [
			pinned,
			waits,
			needsPerson,
			unread,
			personLast,
			notSent,
			sectioned,
			markedUnread,
			working,
			lead,
			activeChild,
		];
		const leads = collectActiveLeadKeys(rows, choices, displayStates);

		for (const candidate of [
			pinned,
			waits,
			needsPerson,
			unread,
			personLast,
			notSent,
			sectioned,
			markedUnread,
			working,
			lead,
		]) {
			expect(
				isFinishedWorkRow(candidate, choices, displayStates, leads),
				candidate.key,
			).toBe(false);
		}
	});

	it("collects unique removable agent IDs and continues bulk cleanup past single failures", async () => {
		const rows = [makeRow("a"), makeRow("b"), makeRow("a")];
		expect(removableFinishedAgentIds(rows)).toEqual(["a", "b"]);

		const progress: [number, number][] = [];
		const remover = vi.fn(async (id: string) => {
			if (id === "b") throw new Error("busy");
		});
		const result = await cleanupFinishedAgents(
			["a", "b", "c"],
			remover,
			(done, total) => progress.push([done, total]),
		);
		expect(result.removed).toEqual(["a", "c"]);
		expect(result.failed).toHaveLength(1);
		expect(result.failed[0]?.agentId).toBe("b");
		expect(progress).toEqual([
			[1, 3],
			[2, 3],
			[3, 3],
		]);
	});
});
