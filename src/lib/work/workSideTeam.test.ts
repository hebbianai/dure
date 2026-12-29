import { describe, expect, it } from "vitest";
import type { WorkClaimRecordV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import {
	buildWorkTeamJobs,
	collectTeamGithubTargets,
	matchClaimsByAgent,
	matchClaimToAgent,
	TEAM_FINISHED_RETENTION_MS,
	type TeamAgentFact,
	type TeamGithubLookup,
} from "@/lib/work/workSideTeam";
import type { TeamBranchPullRequest } from "@/lib/work/workTeamGithub";

const NOW = 1_797_830_000_000;

function agent(over: Partial<TeamAgentFact> & { id: string; title: string }): TeamAgentFact {
	return {
		profile: "local",
		selectKey: `local\n${over.id}`,
		provider: "claude",
		sessionId: `session-${over.id}`,
		worktreePath: `/work/dure/.worktrees/${over.id}`,
		localRepoPath: "/work/dure",
		displayState: "working",
		waits: false,
		atMs: NOW - 60_000,
		...over,
	};
}

function claim(
	over: Partial<WorkClaimRecordV1["claim"]> & { holder: string },
	updatedAtMs = NOW - 30_000,
): WorkClaimRecordV1 {
	return {
		schemaVersion: 1,
		claimedAtMs: updatedAtMs - 10_000,
		updatedAtMs,
		claim: {
			repository: "/work/dure/.git",
			paths: [],
			...over,
		},
	};
}

function githubLookup(
	issues: Record<number, GitHubIssueSummary> = {},
	prs: Record<string, TeamBranchPullRequest> = {},
): TeamGithubLookup {
	return {
		issue: (_repo, num) => issues[num],
		pullRequest: (_repo, branch) => prs[branch],
	};
}

describe("matchClaimToAgent", () => {
	it("matches by sessionId first, else normalized worktree path, and never by holder name", () => {
		const a = agent({
			id: "a",
			title: "login-fix",
			sessionId: "sess-a",
			worktreePath: "/work/dure/.worktrees/login-fix/",
		});
		const b = agent({
			id: "b",
			title: "other",
			sessionId: "sess-b",
			worktreePath: "/work/dure/.worktrees/other",
		});

		expect(
			matchClaimToAgent(
				{ repository: "/work/dure/.git", holder: "other", sessionId: "sess-a", paths: [] },
				[a, b],
			)?.id,
		).toBe("a");

		expect(
			matchClaimToAgent(
				{
					repository: "/work/dure/.git",
					holder: "different-holder",
					worktree: "\\work\\dure\\.worktrees\\login-fix",
					paths: [],
				},
				[a, b],
			)?.id,
		).toBe("a");

		// Never matches by holder name alone.
		expect(
			matchClaimToAgent(
				{ repository: "/work/dure/.git", holder: "login-fix", paths: [] },
				[a, b],
			),
		).toBeUndefined();
	});
});

describe("buildWorkTeamJobs", () => {
	const held = {
		repository: "/work/dure/.git", issue: "418", lead: "lead", claimedAtMs: 1,
		owner: "worker", evidence: [],
	} as const;
	const closed = githubLookup({ 418: { number: 418, title: "Login", closed: true } });

	it.each(["no_worker", "waiting_for_room", "running", "in_review", "merged", "released", "unknown"] as const)(
		"keeps a claimed %s job with a question or unconfirmed message in Waits for you", (state) => {
			for (const request of [{ waitingWords: "May I continue?" }, { unconfirmed: true as const }]) {
				const worker = agent({ id: "worker", title: "Login", displayState: "waiting", waits: true, ...request });
				const jobs = buildWorkTeamJobs({
					agents: [worker], claims: [], nowMs: NOW, github: closed,
					progress: { profile: "local", items: [{ ...held, state }] },
				});
				expect(jobs.waiting).toMatchObject([{
					selectKey: worker.selectKey, issueNumber: 418,
					...(worker.unconfirmed ? { unconfirmed: true } : { subtitle: "May I continue?" }),
				}]);
				expect(jobs.finished).toEqual([]);
				expect(jobs.inProgress).toEqual([]);
			}
		},
	);

	it.each(["no_worker", "waiting_for_room", "unknown"] as const)(
		"folds a closed %s issue without a state line unless work continues", (state) => {
			for (const displayState of ["waiting", "working"] as const) {
				const worker = agent({ id: "worker", title: "Login", displayState });
				const jobs = buildWorkTeamJobs({
					agents: [worker], claims: [], nowMs: NOW, github: closed,
					progress: { profile: "local", items: [{ ...held, state }] },
				});
				const bucket = displayState === "working" ? "inProgress" : "finished";
				expect(jobs[bucket]).toMatchObject([{ issueNumber: 418, title: "Login" }]);
				expect(jobs[bucket][0].progress).toBeUndefined();
			}
		},
	);

	it("keeps a working agent on a closed issue in progress without a lead claim", () => {
		const worker = agent({ id: "worker", title: "Login" });
		const jobs = buildWorkTeamJobs({
			agents: [worker], claims: [claim({ holder: "fix", sessionId: worker.sessionId, issue: "418" })],
			nowMs: NOW, github: closed,
		});
		expect(jobs.inProgress).toMatchObject([{ selectKey: worker.selectKey }]);
	});

	it("keeps each of a worker's claims on the corresponding issue, even if only one Run is named", () => {
		const worker = agent({ id: "w", title: "worker" });
		const item = { repository: "/work/dure/.git", issue: "20", lead: "lead", claimedAtMs: 1,
			state: "running", owner: worker.id, evidence: [] } as const;
		const jobs = buildWorkTeamJobs({
			agents: [worker], claims: [claim({ holder: "fix", sessionId: worker.sessionId, issue: "21" })],
			nowMs: NOW, github: githubLookup(), progress: { profile: "local", items: [
				item, { ...item, issue: "21", state: "unknown", owner: null },
			] },
		});
		expect(jobs.inProgress.map((row) => [row.issueNumber, row.selectKey])).toEqual([
			[20, worker.selectKey], [21, worker.selectKey],
		]);
	});

	it("keeps claimed work on one row even without a list match, and a merge in progress even when GitHub closed the issue", () => {
		const worker = agent({ id: "worker", title: "login-fix", displayState: "exited" });
		const item = {
			repository: "/work/dure/.git", issue: "418", lead: "lead", claimedAtMs: 1,
			state: "merged", owner: null, evidence: [{ kind: "run", agentId: worker.id, status: "ended" }],
		} as const;
		for (const claims of [[], [claim({ holder: "fix", sessionId: worker.sessionId, issue: "#418" })]]) {
			const jobs = buildWorkTeamJobs({
				agents: [worker], claims, nowMs: NOW,
				progress: { profile: "local", items: [item] },
				github: githubLookup({ 418: { number: 418, title: "Login", closed: true } }),
			});
			expect(jobs.finished).toHaveLength(0);
			expect(jobs.inProgress).toHaveLength(1);
			expect(jobs.inProgress[0]).toMatchObject({ issueNumber: 418, selectKey: worker.selectKey, agentTitles: [worker.title] });
		}
	});

	it("does not assign the lead's issue to a namesake on another backend", () => {
		const twin = agent({ id: "worker", title: "twin" });
		const jobs = buildWorkTeamJobs({
			agents: [twin], claims: [], nowMs: NOW, github: githubLookup(),
			progress: { profile: "server", items: [{
				repository: "/work/dure/.git", issue: "418", lead: "lead", claimedAtMs: 1,
				state: "running", owner: "worker", evidence: [],
			}] },
		});
		expect(jobs.inProgress).toHaveLength(2);
		expect(jobs.inProgress.find((row) => row.issueNumber === 418)?.agentTitles).toEqual([]);
	});

	it("groups agents claiming the same repository and issue into one row with PR by branch", () => {
		const bench = agent({
			id: "bench",
			title: "bench-runner",
			provider: "codex",
			displayState: "working",
			atMs: NOW - 5_000,
		});
		const tests = agent({
			id: "tests",
			title: "login-tests",
			provider: "codex",
			displayState: "waiting",
			atMs: NOW - 15_000,
		});
		const result = buildWorkTeamJobs({
			agents: [bench, tests],
			claims: [
				claim({
					holder: "h-bench",
					sessionId: bench.sessionId,
					issue: "418",
					branch: "agent/faster-signin",
				}),
				claim({
					holder: "h-tests",
					sessionId: tests.sessionId,
					issue: "#418",
				}),
			],
			github: githubLookup(
				{
					418: {
						number: 418,
						title: "Start the app faster after signing in",
						closed: false,
						url: "https://github.com/hebbianai/dure/issues/418",
					},
				},
				{
					"agent/faster-signin": {
						number: 422,
						title: "perf: faster start",
						state: "open",
						url: "https://github.com/hebbianai/dure/pull/422",
					},
				},
			),
			nowMs: NOW,
		});

		expect(result.waiting).toHaveLength(0);
		expect(result.finished).toHaveLength(0);
		expect(result.inProgress).toHaveLength(1);
		expect(result.inProgress[0]).toMatchObject({
			title: "Start the app faster after signing in",
			issueNumber: 418,
			issueUrl: "https://github.com/hebbianai/dure/issues/418",
			agentTitles: ["bench-runner", "login-tests"],
			pullRequests: [
				{
					number: 422,
					state: "open",
					url: "https://github.com/hebbianai/dure/pull/422",
				},
			],
			glyphState: "working",
			selectKey: "local\nbench",
		});
	});

	it("falls back to #N with the claim note when gh has no answer", () => {
		const worker = agent({ id: "w1", title: "login-fix" });
		const result = buildWorkTeamJobs({
			agents: [worker],
			claims: [
				claim({
					holder: "h1",
					sessionId: worker.sessionId,
					issue: "2651",
					note: "Right-side Team tab",
				}),
			],
			github: githubLookup(),
			nowMs: NOW,
		});

		expect(result.inProgress[0]).toMatchObject({
			title: "#2651",
			subtitle: "Right-side Team tab",
			agentTitles: ["login-fix"],
		});
	});

	it("puts a job under Waits for you when nobody knows whether its agent has the person's message (#4301)", () => {
		const lost = agent({ id: "lost", title: "lint-run", displayState: "waiting", waits: true, unconfirmed: true });
		const asks = agent({ id: "asks", title: "migration", displayState: "input", waits: true, waitingWords: "Run it?", unconfirmed: true });
		const { waiting, inProgress } = buildWorkTeamJobs({ agents: [lost, asks], claims: [], github: githubLookup(), nowMs: NOW });
		expect(inProgress).toEqual([]);
		const row = (id: string) => waiting.find((each) => each.selectKey === `local\n${id}`);
		expect(row("lost")).toMatchObject({ waits: true, glyphState: "input", unconfirmed: true });
		expect(row("lost")?.subtitle).toBeUndefined();
		// A request's own words come first.
		expect(row("asks")).toMatchObject({ subtitle: "Run it?" });
		expect(row("asks")?.unconfirmed).toBeUndefined();
	});

	it("keeps such a job out of Finished, and opens the agent whose words its row says (#4301)", () => {
		// It ended by itself, which is a need of its own.
		const ended = agent({ id: "ended", title: "lint-run", displayState: "exited", waits: true, unconfirmed: true });
		const alone = buildWorkTeamJobs({ agents: [ended], claims: [], github: githubLookup(), nowMs: NOW });
		expect(alone.finished).toEqual([]);
		expect(alone.waiting.map((row) => row.selectKey)).toEqual(["local\nended"]);
		// A stopped agent waits for nobody: its job keeps its place and says so there.
		const stopped = agent({ id: "stopped", title: "old-run", displayState: "exited", unconfirmed: true });
		const kept = buildWorkTeamJobs({ agents: [stopped], claims: [], github: githubLookup(), nowMs: NOW });
		expect(kept.waiting).toEqual([]);
		expect(kept.finished).toMatchObject([{ selectKey: "local\nstopped", waits: false, unconfirmed: true }]);
		// Beside an agent that runs, the job opens that one and says nothing of
		// the stopped one, whose own row in the list does.
		const on = (...holders: TeamAgentFact[]) =>
			buildWorkTeamJobs({
				agents: holders,
				claims: holders.map((holder, index) => claim({ holder: `h${index}`, sessionId: holder.sessionId, issue: "9" })),
				github: githubLookup(),
				nowMs: NOW,
			}).inProgress;
		const beside = on(stopped, agent({ id: "runs", title: "fix" }));
		expect(beside).toMatchObject([{ selectKey: "local\nruns", waits: false }]);
		expect(beside[0].unconfirmed).toBeUndefined();
		// Of two stopped ones it opens the one its words are about.
		expect(on(agent({ id: "done", title: "docs", displayState: "exited" }), stopped)).toMatchObject([
			{ selectKey: "local\nstopped", waits: false, unconfirmed: true },
		]);
		// Two agents on one job: the first waits only for its message, the second asks.
		const lost = agent({ id: "lost", title: "tests", waits: true, unconfirmed: true });
		const asks = agent({ id: "asks", title: "fix", displayState: "input", waits: true, waitingWords: "Run it?" });
		const claims = [
			claim({ holder: "h1", sessionId: lost.sessionId, issue: "7" }),
			claim({ holder: "h2", sessionId: asks.sessionId, issue: "7" }),
		];
		const shared = buildWorkTeamJobs({ agents: [lost, asks], claims, github: githubLookup(), nowMs: NOW }).waiting;
		expect(shared).toHaveLength(1);
		expect(shared[0]).toMatchObject({ subtitle: "Run it?", selectKey: "local\nasks" });
		expect(shared[0].unconfirmed).toBeUndefined();
	});

	it("places waiting jobs in Waits for you with their request words and orange glyph state", () => {
		const worker = agent({
			id: "mig",
			title: "token-migration",
			displayState: "waiting",
			waits: true,
			waitingWords: "Can I run the migration on the test database?",
		});
		const result = buildWorkTeamJobs({
			agents: [worker],
			claims: [claim({ holder: "h1", sessionId: worker.sessionId, issue: "100" })],
			github: githubLookup({
				100: { number: 100, title: "Move the old sign-in tokens", closed: false },
			}),
			nowMs: NOW,
		});

		expect(result.waiting).toHaveLength(1);
		expect(result.waiting[0]).toMatchObject({
			title: "Move the old sign-in tokens",
			subtitle: "Can I run the migration on the test database?",
			agentTitles: ["token-migration"],
			glyphState: "input",
		});
	});

	it("never guesses finished from a merged PR or resting agent, only from a closed issue or ended unclaimed agent, and drops finished older than 7 days", () => {
		const restingWithMergedPr = agent({
			id: "docs",
			title: "docs-site",
			displayState: "waiting",
		});
		const closedIssueAgent = agent({
			id: "done",
			title: "old-fix",
			displayState: "waiting",
			atMs: NOW - 2 * 24 * 60 * 60 * 1000,
		});
		const ancientClosedAgent = agent({
			id: "ancient",
			title: "very-old",
			displayState: "exited",
			atMs: NOW - TEAM_FINISHED_RETENTION_MS - 1000,
		});
		const endedUnclaimed = agent({
			id: "ended",
			title: "cleanup",
			displayState: "exited",
			atMs: NOW - 3600_000,
		});

		const result = buildWorkTeamJobs({
			agents: [restingWithMergedPr, closedIssueAgent, ancientClosedAgent, endedUnclaimed],
			claims: [
				claim({
					holder: "h-docs",
					sessionId: restingWithMergedPr.sessionId,
					issue: "409",
					branch: "agent/docs-site",
				}),
				claim({
					holder: "h-done",
					sessionId: closedIssueAgent.sessionId,
					issue: "300",
				}),
				claim({
					holder: "h-ancient",
					sessionId: ancientClosedAgent.sessionId,
					issue: "200",
				}),
			],
			github: githubLookup(
				{
					409: { number: 409, title: "Help page for signing in", closed: false },
					300: { number: 300, title: "Closed issue job", closed: true },
					200: { number: 200, title: "Eight-day-old job", closed: true },
				},
				{
					"agent/docs-site": {
						number: 409,
						title: "docs: sign-in help",
						state: "merged",
					},
				},
			),
			nowMs: NOW,
		});

		// Merged PR + resting agent stays in progress while its issue is open.
		expect(result.inProgress.map((row) => row.title)).toEqual([
			"Help page for signing in",
		]);
		// Closed issue (within 7d) + ended unclaimed agent go to finished; 8-day-old is omitted.
		expect(result.finished.map((row) => row.title)).toEqual([
			"cleanup",
			"Closed issue job",
		]);
	});

	it("keeps unclaimed live agents as their own rows without repeating their name", () => {
		const worker = agent({ id: "u1", title: "session-cleanup" });
		const result = buildWorkTeamJobs({
			agents: [worker],
			claims: [],
			github: githubLookup(),
			nowMs: NOW,
		});
		expect(result.inProgress).toHaveLength(1);
		expect(result.inProgress[0]).toMatchObject({
			title: "session-cleanup",
			agentTitles: [],
			selectKey: "local\nu1",
		});
	});

	it("says which server a job's agents run on, each once, and who is there when the job has agents elsewhere too", () => {
		const here = agent({ id: "here", title: "login-fix" });
		const solo = agent({ id: "solo", title: "docs-site", runsOn: "on build-box" });
		const there = agent({ id: "there", title: "bench-runner", runsOn: "on build-box" });
		const thereToo = agent({ id: "there-too", title: "bench-tests", runsOn: "on build-box" });
		const far = agent({ id: "far", title: "gpu-train", runsOn: "on gpu" });
		const farToo = agent({ id: "far-too", title: "gpu-eval", runsOn: "on gpu" });
		const beside = agent({ id: "beside", title: "gpu-notes" });
		const result = buildWorkTeamJobs({
			agents: [here, solo, there, thereToo, far, farToo, beside],
			claims: [
				claim({ holder: "h1", sessionId: there.sessionId, issue: "418" }),
				claim({ holder: "h2", sessionId: thereToo.sessionId, issue: "418" }),
				claim({ holder: "h3", sessionId: far.sessionId, issue: "419" }),
				claim({ holder: "h4", sessionId: farToo.sessionId, issue: "419" }),
				claim({ holder: "h5", sessionId: beside.sessionId, issue: "419" }),
			],
			github: githubLookup(),
			nowMs: NOW,
		});
		const row = (title: string) =>
			result.inProgress.find((each) => each.title === title);
		expect(row("login-fix")?.runsOn).toEqual([]);
		// Its title is already its name: the server alone follows it.
		expect(row("docs-site")).toMatchObject({
			agentTitles: [],
			runsOn: [{ words: "on build-box", agentTitles: [] }],
		});
		expect(row("#418")).toMatchObject({
			agentTitles: ["bench-runner", "bench-tests"],
			runsOn: [{ words: "on build-box", agentTitles: [] }],
		});
		expect(row("#419")).toMatchObject({
			agentTitles: ["gpu-train", "gpu-eval", "gpu-notes"],
			runsOn: [{ words: "on gpu", agentTitles: ["gpu-train", "gpu-eval"] }],
		});
	});

	it("groups claimed issue numbers per repository for one batched lookup", () => {
		const a = agent({ id: "a", title: "a", localRepoPath: "/repo/dure" });
		const b = agent({ id: "b", title: "b", localRepoPath: "/repo/dure" });
		const claims = [
			claim({ holder: "ha", sessionId: a.sessionId, issue: "418", branch: "b-a" }),
			claim({ holder: "hb", sessionId: b.sessionId, issue: "412", branch: "b-b" }),
		];
		const targets = collectTeamGithubTargets(matchClaimsByAgent(claims, [a, b]), [a, b]);
		expect(targets.issuesByRepo).toEqual([
			{ repoPath: "/repo/dure", numbers: [412, 418] },
		]);
		expect(targets.branches).toEqual([
			{ repoPath: "/repo/dure", branch: "b-a", repository: "/work/dure/.git", profile: "local", id: a.id },
			{ repoPath: "/repo/dure", branch: "b-b", repository: "/work/dure/.git", profile: "local", id: b.id },
		]);
	});
});
