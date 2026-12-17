import { describe, expect, it } from "vitest";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { deriveNeedsPerson, type NeedsPersonFailure } from "@/lib/agents/needsPerson";
import {
	deriveNextUp,
	type NextUpFacts,
	nextUpAgentFacts,
	nextUpEntries,
	nextUpEntry,
	nextUpRowPlacement,
	nextUpTarget,
} from "@/lib/agents/nextUp";

type Overrides = Partial<Omit<NextUpFacts, "needsPerson">> & {
	waitingSince?: Record<string, number>;
	failures?: Record<string, NeedsPersonFailure>;
};

/** Each agent's finished turns in one count and how far a mark reads there.
 * Without a mark, this window watched its last turn finish, unread. */
function reads(
	entries: Record<string, { turns: number; read?: number }>,
): Pick<NextUpFacts, "turns" | "readMarks" | "watchedFinishes"> {
	const turns: NextUpFacts["turns"] = {};
	const readMarks: NextUpFacts["readMarks"] = {};
	const watchedFinishes: NextUpFacts["watchedFinishes"] = {};
	for (const [agentId, entry] of Object.entries(entries)) {
		Object.assign(turns, { [agentId]: { terminalEpoch: "t", completed: entry.turns } });
		if (entry.read === undefined) Object.assign(watchedFinishes, { [agentId]: "t" });
		else Object.assign(readMarks, { [agentId]: { t: entry.read } });
	}
	return { turns, readMarks, watchedFinishes };
}

/** Next up over the needs-person map the window derives from the same facts. */
function facts({ waitingSince = {}, failures = {}, ...overrides }: Overrides): NextUpFacts {
	const base = {
		agentIds: [],
		displayStates: {},
		turns: {},
		readMarks: {},
		watchedFinishes: {},
		episodeKinds: {},
		episodeAt: {},
		...overrides,
	};
	return {
		...base,
		needsPerson: deriveNeedsPerson(
			base.agentIds.map((id) => ({ id })),
			{ displayStates: base.displayStates, waitingSince, failures },
		),
	};
}

function exitCapsule(patch: Partial<NeedsPersonFailure> = {}): NeedsPersonFailure {
	return {
		sessionId: "session-1",
		workspaceId: "workspace-1",
		terminalEpoch: "terminal-1",
		code: "provider_exited",
		occurredUnixMs: "1500",
		...patch,
	};
}

describe("deriveNextUp", () => {
	it("lists Host attention oldest wait first, with unobserved starts ahead", () => {
		const nextUp = deriveNextUp(
			facts({
				agentIds: ["late", "working", "unseen", "early", "failed"],
				displayStates: {
					late: "blocked",
					working: "working",
					unseen: "input",
					early: "input",
					failed: "error",
				},
				waitingSince: { late: 3_000, early: 1_000, failed: 2_000 },
			}),
		);
		expect(nextUp.needsYou).toEqual([
			{ agentId: "unseen", reason: "input", state: "input" },
			{ agentId: "early", reason: "input", state: "input", sinceMs: 1_000 },
			{ agentId: "failed", reason: "error", state: "error", sinceMs: 2_000 },
			{ agentId: "late", reason: "approval", state: "blocked", sinceMs: 3_000 },
		]);
		expect(nextUp.results).toEqual([]);
	});

	it("lists an unexpected exit by the Host's exit time, with its sign-in cause", () => {
		const nextUp = deriveNextUp(
			facts({
				agentIds: ["approval", "crashed", "signedOut", "stopped"],
				displayStates: {
					approval: "blocked",
					crashed: "exited",
					signedOut: "exited",
					stopped: "exited",
				},
				waitingSince: { approval: 2_000 },
				...reads({ stopped: { turns: 1 } }),
				episodeKinds: { stopped: "done" },
				failures: {
					crashed: exitCapsule(),
					signedOut: exitCapsule({
						code: "provider_exited_at_sign_in",
						occurredUnixMs: "2500",
					}),
				},
			}),
		);
		expect(nextUp.needsYou).toEqual([
			{ agentId: "crashed", reason: "unexpected_exit", state: "exited", sinceMs: 1_500 },
			{ agentId: "approval", reason: "approval", state: "blocked", sinceMs: 2_000 },
			{
				agentId: "signedOut",
				reason: "unexpected_exit",
				state: "exited",
				sinceMs: 2_500,
				signIn: true,
			},
		]);
		// A stop someone asked for leaves no capsule: its last turn is a result.
		expect(nextUp.results.map((entry) => entry.agentId)).toEqual(["stopped"]);
	});

	it("lists exactly the agents the needs-person map holds", () => {
		const nextUp = deriveNextUp(
			facts({
				agentIds: ["unresolved"],
				failures: { unresolved: exitCapsule() },
			}),
		);
		expect(nextUp.needsYou).toEqual([
			{ agentId: "unresolved", reason: "unexpected_exit", state: "unknown", sinceMs: 1_500 },
		]);
	});

	it("lists results since a moment for a surface with its own window, read ones included", () => {
		const input = facts({
			agentIds: ["read", "unread", "yesterday", "waiting"],
			displayStates: {
				read: "waiting",
				unread: "waiting",
				yesterday: "waiting",
				waiting: "blocked",
			},
			...reads({
				read: { turns: 2, read: 2 },
				unread: { turns: 2 },
				yesterday: { turns: 1 },
				waiting: { turns: 1 },
			}),
			episodeKinds: {
				read: "done",
				unread: "done",
				yesterday: "done",
				waiting: "approval",
			},
			episodeAt: { read: 2_000, unread: 3_000, yesterday: 500, waiting: 2_500 },
		});
		const today = deriveNextUp(input, 1_000);
		expect(today.results.map((entry) => entry.agentId)).toEqual(["read", "unread"]);
		// The needs-you half is the same either way.
		expect(today.needsYou).toEqual(deriveNextUp(input).needsYou);
		// Next up's own window: unread ones, oldest first.
		expect(deriveNextUp(input).results.map((entry) => entry.agentId)).toEqual([
			"yesterday",
			"unread",
		]);
	});

	it("breaks equal waits by agent order", () => {
		const nextUp = deriveNextUp(
			facts({
				agentIds: ["b", "a"],
				displayStates: { a: "blocked", b: "blocked" },
			}),
		);
		expect(nextUp.needsYou.map((item) => item.agentId)).toEqual(["b", "a"]);
	});

	it("keeps an unread result until work resumes", () => {
		const states: Record<string, AgentDisplayState> = {
			resting: "waiting",
			unobserved: "unknown",
			exited: "exited",
			read: "waiting",
			resumed: "working",
			approval: "waiting",
		};
		const nextUp = deriveNextUp(
			facts({
				agentIds: Object.keys(states),
				displayStates: states,
				// The approval agent finished no turn anyone could read.
				...reads({
					resting: { turns: 2, read: 1 },
					unobserved: { turns: 1 },
					exited: { turns: 1 },
					read: { turns: 2, read: 2 },
					resumed: { turns: 3 },
				}),
				episodeKinds: {
					resting: "done",
					unobserved: "done",
					exited: "done",
					read: "done",
					resumed: "done",
					approval: "approval",
				},
				episodeAt: { resting: 4_000, exited: 5_000 },
			}),
		);
		expect(nextUp.results).toEqual([
			{ agentId: "unobserved", reason: "result", state: "unknown" },
			{ agentId: "resting", reason: "result", state: "waiting", sinceMs: 4_000 },
			{ agentId: "exited", reason: "result", state: "exited", sinceMs: 5_000 },
		]);
	});

	it("lists a result its backend's mark leaves unread, also one this window did not watch finish", () => {
		const nextUp = deriveNextUp(
			facts({
				agentIds: ["before", "read", "untracked"],
				displayStates: { before: "waiting", read: "waiting", untracked: "waiting" },
				turns: {
					before: { terminalEpoch: "t", completed: 3 },
					read: { terminalEpoch: "t", completed: 3 },
					untracked: { terminalEpoch: "t", completed: 3 },
				},
				readMarks: { before: { t: 2 }, read: { t: 3 } },
			}),
		);
		// A count nobody marked and this window did not watch finish says
		// nothing about its results.
		expect(nextUp.results).toEqual([
			{ agentId: "before", reason: "result", state: "waiting" },
		]);
	});

	it("skips agents the watcher has not resolved", () => {
		expect(deriveNextUp(facts({ agentIds: ["a"] }))).toEqual({
			needsYou: [],
			results: [],
		});
	});
});

describe("nextUpEntry", () => {
	it("is the entry the list holds, so one agent reads the same everywhere", () => {
		const all = facts({
			agentIds: ["approval", "finished", "idle", "exited"],
			displayStates: {
				approval: "blocked",
				finished: "waiting",
				idle: "waiting",
				exited: "exited",
			},
			...reads({ finished: { turns: 1 } }),
			episodeKinds: { finished: "done" },
			episodeAt: { finished: 40 },
			failures: { exited: exitCapsule({ code: "provider_exited_at_sign_in" }) },
		});
		const listed = nextUpEntries(deriveNextUp(all));
		for (const agentId of all.agentIds) {
			expect(nextUpEntry(agentId, nextUpAgentFacts(all, agentId))).toEqual(
				listed.find((entry) => entry.agentId === agentId),
			);
		}
	});

	it("places an entry in the row vocabulary: needs-person or has-result", () => {
		expect(
			nextUpRowPlacement({
				agentId: "a",
				reason: "unexpected_exit",
				state: "exited",
				sinceMs: 10,
				signIn: true,
			}),
		).toEqual({
			state: "exited",
			needsPerson: { reason: "unexpected_exit", signIn: true },
			sinceMs: 10,
		});
		expect(
			nextUpRowPlacement({ agentId: "a", reason: "result", state: "waiting" }),
		).toEqual({ state: "waiting", hasResult: true });
	});
});

describe("nextUpTarget", () => {
	const nextUp = deriveNextUp(
		facts({
			agentIds: ["a", "b", "c"],
			displayStates: { a: "blocked", b: "blocked", c: "waiting" },
			...reads({ c: { turns: 1 } }),
			episodeKinds: { c: "done" },
		}),
	);
	const entries = nextUpEntries(nextUp);

	it("starts from the top when the focused agent is not waiting", () => {
		expect(nextUpTarget(entries, undefined)?.agentId).toBe("a");
		expect(nextUpTarget(entries, "elsewhere")?.agentId).toBe("a");
	});

	it("steps past the focused agent through needs-you and then results", () => {
		expect(nextUpTarget(entries, "a")?.agentId).toBe("b");
		expect(nextUpTarget(entries, "b")?.agentId).toBe("c");
		expect(nextUpTarget(entries, "c")?.agentId).toBe("a");
	});

	it("has nowhere to go when nothing waits", () => {
		expect(nextUpTarget([], "a")).toBeUndefined();
	});
});
