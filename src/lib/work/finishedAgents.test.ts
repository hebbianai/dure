import { describe, expect, it, vi } from "vitest";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import cases from "./finishedAgents.cases.json";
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
		received?: boolean;
		unconfirmed?: boolean;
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
						...(options.received ? { messagesReceived: true as const } : {}),
						...(options.unconfirmed ? { messagesUnconfirmed: true as const } : {}),
						...(options.asking ? { asking: options.asking } : {}),
						...(options.notSent ? { notSent: options.notSent } : {}),
						source: { profile: "local" },
					},
				}
			: {}),
	};
}

describe("finishedAgents", () => {
	it.each(cases)("$name", (test) => {
		const lead = makeRow("lead", {
			...test, session: "live", withDirect: !test.noMessage,
			newestAuthor: test.person ? "person" : undefined,
		});
		lead.startWaits = test.startWaits;
		const worker = makeRow("worker", { lead: "lead", session: "live", withDirect: true });
		const rows = test.worker ? [lead, worker] : [lead];
		const choices = test.section ? changeRow(noChoices, lead, { operation: "move", section: test.section })
			: test.marked ? changeRow(noChoices, lead, { operation: "unread" }) : noChoices;
		const states = { lead: test.state ?? "waiting", worker: test.worker } as Record<string, AgentDisplayState>;
		const nowMs = 1_000 + (test.minutes ?? 1440) * 60_000;
		if (test.maintenance) lead.agent!.activityAt = nowMs;
		if (test.active !== undefined) lead.agent!.activityAt = nowMs - test.active * 60_000;
		if (test.rested !== undefined) lead.agent!.restingSince = nowMs - test.rested * 60_000;
		const facts = {
			nowMs,
			turns: new Map(rows.map((row) => [row.key, test.completed ?? true])),
		};
		const leads = collectActiveLeadKeys(rows, choices, states, facts);
		expect(isFinishedWorkRow(lead, choices, states, leads, facts)).toBe(test.finished);
		if (test.worker) expect(isFinishedWorkRow(worker, choices, states, leads, facts)).toBe(test.finished);
	});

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

	it("lets an ended agent finish once it had the person's last message, unless something is for the person (#4436)", () => {
		const had = { newestAuthor: "person-me", received: true };
		const finished = (options: Parameters<typeof makeRow>[1]) =>
			isFinishedWorkRow(makeRow("ended", options), noChoices, {}, new Set());
		expect(finished(had)).toBe(true);
		expect(finished({ newestAuthor: "person-me" })).toBe(false);
		for (const more of [{ unread: 1 }, { asking: 1 }, { notSent: true }, { needsPerson: true }])
			expect(finished({ ...had, ...more }), JSON.stringify(more)).toBe(false);
	});

	describe("a conversation whose agent was removed (#3622)", () => {
		/** The app lists no agent for it; `here` is what its backend says. */
		function unlisted(id: string, here: boolean | undefined, options: Parameters<typeof makeRow>[1] = {}) {
			const { agent: _agent, ...row } = makeRow(id, { withDirect: true, ...options });
			const [party] = row.direct!.with;
			return { ...row, direct: { ...row.direct!, with: [{ ...party, ...(here === undefined ? {} : { here }) }] } };
		}

		it("folds, and has nothing left to clean up", () => {
			const removed = unlisted("removed", false);
			expect(isFinishedWorkRow(removed, noChoices, {}, new Set())).toBe(true);
			expect(removableFinishedAgentIds([removed])).toEqual([]);
		});

		it("stays where it is when its backend doesn't say the agent is gone", () => {
			for (const here of [true, undefined]) {
				expect(isFinishedWorkRow(unlisted("unlisted", here), noChoices, {}, new Set())).toBe(false);
			}
			const { direct: _direct, ...startWaits } = unlisted("never-started", false);
			expect(isFinishedWorkRow(startWaits, noChoices, {}, new Set())).toBe(false);
		});

		it("stays while the person has the last word, which its agent's start may still carry", () => {
			const lastWord = unlisted("last-word", false, { newestAuthor: "person-me" });
			expect(isFinishedWorkRow(lastWord, noChoices, {}, new Set())).toBe(false);
			const [party] = lastWord.direct.with;
			const wasHere = { ...lastWord, direct: { ...lastWord.direct, with: [{ ...party, provider: "claude" as const }] } };
			expect(isFinishedWorkRow(wasHere, noChoices, {}, new Set()), "its backend had it once").toBe(true);
			const withdrawn = { ...lastWord, direct: { ...lastWord.direct, messagesWithdrawn: true as const } };
			expect(isFinishedWorkRow(withdrawn, noChoices, {}, new Set())).toBe(true);
		});

		it("stays while something in it is for the person, or they gave it a place", () => {
			const removed = unlisted("removed", false);
			for (const row of [
				unlisted("unread", false, { unread: 1 }),
				unlisted("asks", false, { asking: 1 }),
				unlisted("not-sent", false, { notSent: true }),
				{ ...removed, startWaits: true },
			]) {
				expect(isFinishedWorkRow(row, noChoices, {}, new Set()), row.key).toBe(false);
			}
			for (const change of [{ operation: "move", section: "Release" }, { operation: "unread" }] as const) {
				expect(isFinishedWorkRow(removed, changeRow(noChoices, removed, change), {}, new Set())).toBe(false);
			}
			expect(isFinishedWorkRow(removed, noChoices, {}, new Set([removed.key]))).toBe(false);
		});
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

	it("checks each target against current work after the preceding removal", async () => {
		const active = new Set<string>();
		const remove = vi.fn(async () => { active.add("resumed"); });
		const result = await cleanupFinishedAgents(
			["first", "resumed", "last"], remove, undefined, (key) => !active.has(key),
		);
		expect(result).toEqual({ removed: ["first", "last"], failed: [] });
		expect(remove.mock.calls).toEqual([["first"], ["last"]]);
	});

	it("keeps unfinished agents and their leads out of Finished until dismissed", () => {
		const choices = emptyChoices();
		const lead = makeRow("lead", {
			agent: {
				id: "lead",
				name: "lead",
				profile: "local",
				session: "ended",
				app: managedAgentFixture({ id: "lead", name: "lead" }),
			},
		});
		const child = makeRow("child", {
			agent: {
				id: "child",
				name: "child",
				profile: "local",
				session: "ended",
				lead: lead.key,
				app: managedAgentFixture({ id: "child", name: "child" }),
			},
		});
		const rows = [lead, child];
		const displayStates = { lead: "exited" as const, child: "exited" as const };
		const withUnfinished = {
			nowMs: Date.now(),
			turns: new Map<string, boolean>(),
			unfinished: { "local:child": true },
		};
		const activeLeads = collectActiveLeadKeys(
			rows,
			choices,
			displayStates,
			withUnfinished,
		);
		expect(activeLeads.has(lead.key)).toBe(true);
		expect(
			isFinishedWorkRow(child, choices, displayStates, activeLeads, withUnfinished),
		).toBe(false);
		expect(
			isFinishedWorkRow(lead, choices, displayStates, activeLeads, withUnfinished),
		).toBe(false);

		// Once dismissed (removed from unfinished), both cleanly fold into Finished.
		const afterDismiss = {
			nowMs: Date.now(),
			turns: new Map<string, boolean>(),
			unfinished: {},
		};
		const leadsAfter = collectActiveLeadKeys(
			rows,
			choices,
			displayStates,
			afterDismiss,
		);
		expect(leadsAfter.size).toBe(0);
		expect(
			isFinishedWorkRow(child, choices, displayStates, leadsAfter, afterDismiss),
		).toBe(true);
		expect(
			isFinishedWorkRow(lead, choices, displayStates, leadsAfter, afterDismiss),
		).toBe(true);
	});
});
