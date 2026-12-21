import { describe, expect, it } from "vitest";
import type { WorkClaimRecordV1 } from "@/lib/ipc/dureWorkClaims";
import type {
	GitHubBranchPullRequest,
	GitHubIssueSummary,
} from "@/lib/ipc/github";
import {
	buildWorkTeamJobs,
	matchClaimToAgent,
	TEAM_FINISHED_RETENTION_MS,
	type TeamAgentFact,
	type TeamGithubLookup,
} from "@/lib/work/workSideTeam";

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
	prs: Record<string, GitHubBranchPullRequest> = {},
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
				{ 418: { number: 418, title: "Start the app faster after signing in", closed: false } },
				{
					"agent/faster-signin": {
						number: 418,
						title: "perf: faster start",
						state: "open",
						headRefName: "agent/faster-signin",
						url: "https://github.com/hebbianai/dure/pull/418",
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
			agentTitles: ["bench-runner", "login-tests"],
			pullRequests: [{ number: 418, url: "https://github.com/hebbianai/dure/pull/418" }],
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
						headRefName: "agent/docs-site",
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
});
