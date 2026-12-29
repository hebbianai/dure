// Pure job-row model for the Work conversation's Team tab (#2651):
// one row per claimed job (or per unclaimed managed agent so nobody
// disappears), grouped into Waits for you, In progress, and Finished.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { PullRequestReview } from "@/lib/ipc/dureRunLaunch";
import { t } from "@/lib/i18n";
import type { WorkClaimProgressV1, WorkClaimRecordV1, WorkClaimV1 } from "@/lib/ipc/dureWorkClaims";
import type { GitHubIssueSummary } from "@/lib/ipc/github";
import {
	claimCheckout,
	claimIssueUrl,
	parseClaimIssueNumber,
	type TeamBranchPullRequest,
} from "@/lib/work/workTeamGithub";
import type { Project, Provider } from "@/types";

type TeamClaim = WorkClaimRecordV1 & { readonly profile?: string };

interface TeamProgress {
	profile: string;
	items: readonly WorkClaimProgressV1[];
	project?: Project;
}

function leadCheckout(progress: TeamProgress | undefined, repository: string) {
	if (!progress?.project?.isRepo) return;
	const project = claimCheckout(repository, progress.project);
	return project?.kind === "local" ? project.path : undefined;
}

function progressLabel(item: WorkClaimProgressV1): string {
	switch (item.state) {
		case "no_worker": return t("work.side.team.noWorker");
		case "waiting_for_room": return t("work.side.team.waitingToStart");
		case "running": return t("common.working");
		case "in_review": return t("work.side.team.inReview");
		case "merged": return t("work.side.team.merged");
		case "released": {
			const release = item.evidence.find((entry) => entry.kind === "release");
			if (release) return t("work.side.team.released", { tag: release.tag });
		}
	}
	return t("work.side.team.stateUnknown");
}

/** Finished jobs and ended agents drop out of the Team list after seven days;
 * nothing is deleted, and search still finds them. */
export const TEAM_FINISHED_RETENTION_MS = 7 * 24 * 60 * 60 * 1000;

export interface TeamAgentFact {
	readonly id: string;
	readonly profile: string;
	/** Selection key in `useWorkConversationStore` (`${profile}\n${id}`). */
	readonly selectKey: string;
	readonly title: string;
	readonly provider: Provider;
	readonly sessionId: string;
	readonly worktreePath?: string;
	/** Local checkout path suitable for desktop `gh` calls; absent for SSH. */
	readonly localRepoPath?: string;
	readonly displayState?: AgentDisplayState;
	/** True when this agent waits for the person (approval, question, or unread
	 * conversation). */
	readonly waits: boolean;
	/** The request's own words when waiting for the person. */
	readonly waitingWords?: string;
	/** Nobody knows whether it has the person's message (#4301): it waits, as
	 * its row in Work's list does, unless it is stopped. */
	readonly unconfirmed?: true;
	/** Newest message or activity timestamp. */
	readonly atMs?: number;
	/** Where it runs, in words, when a server runs it ("on build-box"). */
	readonly runsOn?: string;
}

interface TeamJobPlace {
	/** "on build-box". */
	readonly words: string;
	/** The agents there, when the job has agents elsewhere too; none when all
	 * of them are there, as the row's agents then need no telling apart. */
	readonly agentTitles: readonly string[];
}

interface TeamJobPullRequest {
	readonly number: number;
	readonly state: "open" | "closed" | "merged";
	readonly checksFailed?: true;
	readonly review?: PullRequestReview;
	readonly url?: string;
}

export interface TeamJobRow {
	readonly key: string;
	readonly progress?: string;
	/** The job's primary headline: GitHub issue title, `#N`, claim note, or the
	 * agent's own title when it has no claim. */
	readonly title: string;
	/** Second line: the waiting request's own words, or the claim's note when
	 * `gh` had no answer for an issue claim. */
	readonly subtitle?: string;
	/** Nobody knows whether the agent its row opens has the person's message
	 * (#4301), and its second line, with no other words, says that. */
	readonly unconfirmed?: true;
	/** Issue number when this job is linked to a GitHub issue. */
	readonly issueNumber?: number;
	/** Issue URL when GitHub answered with one. */
	readonly issueUrl?: string;
	/** Names of the agents working on this job; omitted when the row is an
	 * unclaimed agent whose title is already its name. */
	readonly agentTitles: readonly string[];
	/** The servers the job's agents run on: each once, in agent order. */
	readonly runsOn: readonly TeamJobPlace[];
	/** Pull requests whose head branch matches a claim's branch on this job. */
	readonly pullRequests: readonly TeamJobPullRequest[];
	/** Representative provider and display state for the 14px glyph. */
	readonly provider?: Provider;
	readonly glyphState?: AgentDisplayState;
	readonly waits: boolean;
	/** True when any agent on the job is actively working right now. */
	readonly working: boolean;
	/** Most recent timestamp for display and sorting. */
	readonly atMs?: number;
	/** Conversation key opened when this job row is clicked. */
	readonly selectKey?: string;
	readonly bucket: "waiting" | "inProgress" | "finished";
}

export interface TeamJobsView {
	readonly waiting: readonly TeamJobRow[];
	readonly inProgress: readonly TeamJobRow[];
	readonly finished: readonly TeamJobRow[];
}

export interface TeamGithubLookup {
	issue(repoPath: string, number: number): GitHubIssueSummary | null | undefined;
	pullRequest(
		repoPath: string,
		branch: string,
	): TeamBranchPullRequest | null | undefined;
}

/** Normalizes a worktree path across platforms and trailing separators. */
export function normalizeWorktreePath(path: string | undefined): string | undefined {
	if (!path) return undefined;
	const normalized = path.trim().replace(/\\/g, "/").replace(/\/+$/, "");
	return normalized.length > 0 ? normalized : undefined;
}

/** Matches a work claim to one of `agents`: first by `sessionId`, else by
 * normalized `worktree` path, NEVER by holder or agent name. */
export function matchClaimToAgent<A extends Pick<TeamAgentFact, "sessionId" | "worktreePath">>(
	claim: WorkClaimV1,
	agents: readonly A[],
): A | undefined {
	if (claim.sessionId) {
		const bySession = agents.find((agent) => agent.sessionId === claim.sessionId);
		if (bySession) return bySession;
	}
	const claimWorktree = normalizeWorktreePath(claim.worktree);
	if (claimWorktree) {
		return agents.find(
			(agent) => normalizeWorktreePath(agent.worktreePath) === claimWorktree,
		);
	}
	return undefined;
}

/** Matches each claim record to at most one agent in `agents`. If an agent has
 * multiple claims, the most recently updated claim wins. */
export function matchClaimsByAgent(
	claims: readonly TeamClaim[],
	agents: readonly TeamAgentFact[],
): ReadonlyMap<string, WorkClaimRecordV1> {
	const matched = new Map<string, WorkClaimRecordV1>();
	for (const record of claims) {
		const candidates = record.profile ? agents.filter((agent) => agent.profile === record.profile) : agents;
		const agent = matchClaimToAgent(record.claim, candidates);
		if (!agent) continue;
		const previous = matched.get(agent.selectKey);
		if (!previous || record.updatedAtMs >= previous.updatedAtMs) {
			matched.set(agent.selectKey, record);
		}
	}
	return matched;
}

interface TeamBranchTarget {
	repoPath: string;
	branch: string;
	repository: string;
	profile: string;
	id: string;
}

/** The cache shares each branch lookup. Keep every claiming agent because
 * only the Run that opened the pull request can supply its checks. */
export function collectTeamGithubTargets(
	claimsByAgent: ReadonlyMap<string, WorkClaimRecordV1>,
	agents: readonly TeamAgentFact[],
	progress?: TeamProgress,
): {
	readonly issuesByRepo: readonly {
		readonly repoPath: string;
		readonly numbers: readonly number[];
	}[];
	readonly branches: readonly TeamBranchTarget[];
} {
	const issuesByRepoMap = new Map<string, Set<number>>();
	const branches: TeamBranchTarget[] = [];
	const addIssue = (repoPath: string, number: number) => {
		const numbers = issuesByRepoMap.get(repoPath) ?? new Set<number>();
		numbers.add(number);
		issuesByRepoMap.set(repoPath, numbers);
	};

	for (const item of progress?.items ?? []) {
		const path = leadCheckout(progress, item.repository);
		const number = parseClaimIssueNumber(item.issue);
		if (path && number !== undefined) addIssue(path, number);
	}

	for (const agent of agents) {
		if (!agent.localRepoPath) continue;
		const record = claimsByAgent.get(agent.selectKey);
		if (!record) continue;
		const number = parseClaimIssueNumber(record.claim.issue);
		if (number !== undefined) {
			// A worker can have its own worktree for an issue already in the lead's batch.
			const path = leadCheckout(progress, record.claim.repository);
			if (!path || !issuesByRepoMap.get(path)?.has(number)) addIssue(agent.localRepoPath, number);
		}
		if (record.claim.branch) {
			branches.push({
				repoPath: agent.localRepoPath,
				branch: record.claim.branch,
				repository: record.claim.repository,
				profile: agent.profile,
				id: agent.id,
			});
		}
	}

	const issuesByRepo = [...issuesByRepoMap.entries()]
		.sort(([a], [b]) => a.localeCompare(b))
		.map(([repoPath, set]) => ({
			repoPath,
			numbers: [...set].sort((a, b) => a - b),
		}));
	branches.sort(
		(a, b) =>
			a.repoPath.localeCompare(b.repoPath) || a.branch.localeCompare(b.branch),
	);
	return { issuesByRepo, branches };
}

interface JobGroup {
	readonly key: string;
	readonly progress?: WorkClaimProgressV1;
	readonly issueNumber?: number;
	readonly rawIssue?: string;
	readonly entries: { readonly agent: TeamAgentFact; readonly record?: WorkClaimRecordV1 }[];
}

function normalizedIssueKey(issue: string | undefined): {
	key: string;
	number?: number;
	raw: string;
} | undefined {
	if (!issue?.trim()) return undefined;
	const number = parseClaimIssueNumber(issue);
	if (number !== undefined) {
		return { key: String(number), number, raw: `#${number}` };
	}
	const trimmed = issue.trim();
	return { key: trimmed, raw: trimmed };
}

function representativeAgent(agents: readonly TeamAgentFact[]): TeamAgentFact {
	return (
		// The one whose words the row says, so the row opens that agent.
		agents.find((agent) => agent.waits && agent.waitingWords) ??
		agents.find((agent) => agent.waits && agent.unconfirmed) ??
		agents.find((agent) => agent.waits) ??
		agents.find((agent) => agent.displayState === "working") ??
		agents.find((agent) => agent.displayState !== "exited") ??
		agents.find((agent) => agent.unconfirmed) ??
		agents[0]
	);
}

function glyphStateOf(
	agents: readonly TeamAgentFact[],
	waits: boolean,
): AgentDisplayState | undefined {
	if (waits) {
		const waitingAgent = agents.find((agent) => agent.waits);
		const state = waitingAgent?.displayState;
		if (
			state === "blocked" ||
			state === "input" ||
			state === "signedOut" ||
			state === "limit"
		) {
			return state;
		}
		// Orange corner dot for any message or question that waits for the person.
		return "input";
	}
	if (agents.some((agent) => agent.displayState === "working")) {
		return "working";
	}
	if (agents.every((agent) => agent.displayState === "exited")) {
		return "exited";
	}
	return "waiting";
}

function newestTimestamp(
	entries: readonly { readonly agent: TeamAgentFact; readonly record?: WorkClaimRecordV1 }[],
): number | undefined {
	let best: number | undefined;
	for (const { agent, record } of entries) {
		const candidate = agent.atMs ?? record?.updatedAtMs;
		if (candidate !== undefined && (best === undefined || candidate > best)) {
			best = candidate;
		}
	}
	return best;
}

/** The servers a job's agents run on, with who is there when not all are. */
function jobPlaces(agents: readonly TeamAgentFact[]): TeamJobPlace[] {
	const titlesAt = new Map<string, string[]>();
	for (const agent of agents) {
		if (!agent.runsOn) continue;
		const titles = titlesAt.get(agent.runsOn) ?? [];
		titles.push(agent.title);
		titlesAt.set(agent.runsOn, titles);
	}
	return [...titlesAt].map(([words, titles]) => ({
		words,
		agentTitles: titles.length === agents.length ? [] : titles,
	}));
}

/** Builds the Team tab's grouped job rows from direct managed agents, their
 * matched work claims, and cached GitHub issue/PR lookups. */
export function buildWorkTeamJobs({
	agents,
	claims,
	progress,
	github,
	failedChecks,
	reviews,
	nowMs,
}: {
	agents: readonly TeamAgentFact[];
	claims: readonly TeamClaim[];
	progress?: TeamProgress;
	github: TeamGithubLookup;
	failedChecks?: ReadonlySet<string>;
	reviews?: ReadonlyMap<string, PullRequestReview>;
	nowMs: number;
}): TeamJobsView {
	const claimsByAgent = matchClaimsByAgent(claims, agents);
	const groups = new Map<string, JobGroup>();
	const byWorker = new Map<string, Set<JobGroup>>();
	for (const item of progress?.items ?? []) {
		const issue = normalizedIssueKey(item.issue);
		if (!issue) continue;
		const key = `issue:${item.repository}\0${issue.key}`;
		const group: JobGroup = {
			key, issueNumber: issue.number, rawIssue: issue.raw, progress: item, entries: [],
		};
		groups.set(key, group);
		// Even when work_claim.list has no session or worktree to join on,
		// progress names the agents whose Runs belong to this issue.
		const attach = (id: string) => {
			if (id === item.lead) return;
			const jobs = byWorker.get(id) ?? new Set();
			jobs.add(group);
			byWorker.set(id, jobs);
		};
		if (item.owner) attach(item.owner);
		for (const entry of item.evidence) if ("agentId" in entry) attach(entry.agentId);
	}

	for (const agent of agents) {
		const record = claimsByAgent.get(agent.selectKey);
		const issue = normalizedIssueKey(record?.claim.issue);
		const key =
			record && issue
				? `issue:${record.claim.repository}\0${issue.key}`
				: record
					? `claim:${record.claim.repository}\0${record.claim.holder}`
					: `agent:${agent.selectKey}`;
		const assigned = agent.profile === progress?.profile && byWorker.get(agent.id);
		if (assigned) {
			for (const job of assigned) {
				job.entries.push({ agent, record: job.key === key ? record : undefined });
			}
			if (!issue || [...assigned].some((job) => job.key === key)) continue;
		}
		const existing = groups.get(key);
		if (existing) {
			existing.entries.push({ agent, record });
		} else {
			groups.set(key, {
				key,
				...(issue?.number === undefined ? {} : { issueNumber: issue.number }),
				...(issue ? { rawIssue: issue.raw } : {}),
				entries: [{ agent, record }],
			});
		}
	}

	const waiting: TeamJobRow[] = [];
	const inProgress: TeamJobRow[] = [];
	const finished: TeamJobRow[] = [];

	for (const group of groups.values()) {
		const claim = group.progress;
		const groupAgents = group.entries.map((entry) => entry.agent);
		const hasClaim = group.entries.some((entry) => entry.record !== undefined);
		const primary = representativeAgent(groupAgents);
		const waits = groupAgents.some((agent) => agent.waits);
		const working = groupAgents.some((agent) => agent.displayState === "working");
		const allEnded = groupAgents.every((agent) => agent.displayState === "exited");
		const atMs = newestTimestamp(group.entries);

		const checkout = claim && leadCheckout(progress, claim.repository);
		let issueSummary = checkout && group.issueNumber !== undefined
			? github.issue(checkout, group.issueNumber) : undefined;
		if (!issueSummary && group.issueNumber !== undefined) {
			for (const agent of groupAgents) {
				if (!agent.localRepoPath) continue;
				const looked = github.issue(agent.localRepoPath, group.issueNumber);
				if (looked) {
					issueSummary = looked;
					break;
				}
			}
		}

		// Collect PRs matched strictly by head branch == claim.branch.
		const prSeen = new Set<number>();
		const pullRequests: TeamJobPullRequest[] = [];
		for (const { agent, record } of group.entries) {
			if (!agent.localRepoPath || !record?.claim.branch) continue;
			const pr = github.pullRequest(agent.localRepoPath, record.claim.branch);
			if (pr && !prSeen.has(pr.number)) {
				prSeen.add(pr.number);
				const { url } = pr;
				// Without a forge summary we cannot distinguish a push that started no checks.
				const failed = pr.state === "open" && pr.checks?.failed !== 0 && url && failedChecks?.has(url);
				const review = pr.state === "open" && url && reviews?.get(url);
				pullRequests.push({
					number: pr.number,
					state: pr.state,
					...(url ? { url } : {}),
					...(failed ? { checksFailed: true } : {}),
					...(review ? { review } : {}),
				});
			}
		}

		// A question or an unconfirmed message (#4301) still needs the person,
		// even after release. Closure alone never ends active work or review.
		const closed = issueSummary?.closed === true && (!claim ||
			claim.state === "no_worker" || claim.state === "waiting_for_room" || claim.state === "unknown");
		const isFinished = !waits && (claim?.state === "released" ||
			(closed && !working) || (!claim && !hasClaim && allEnded));

		if (
			!claim && isFinished &&
			atMs !== undefined &&
			nowMs - atMs > TEAM_FINISHED_RETENTION_MS
		) {
			continue;
		}

		const claimNote = group.entries
			.map((entry) => entry.record?.claim.note?.trim())
			.find((note): note is string => Boolean(note));

		let title: string;
		let subtitle: string | undefined;
		let showAgentLine = true;

		if (group.rawIssue) {
			if (issueSummary?.title) {
				title = issueSummary.title;
			} else {
				title = group.rawIssue;
				if (!waits && !primary?.unconfirmed && claimNote) subtitle = claimNote;
			}
		} else if (claimNote) {
			title = claimNote;
		} else {
			title = primary.title;
			showAgentLine = groupAgents.length > 1 || pullRequests.length > 0;
		}

		if (waits) {
			const waitingWords = groupAgents.find((agent) => agent.waits && agent.waitingWords)?.waitingWords;
			if (waitingWords) subtitle = waitingWords;
		}
		const unconfirmed = !subtitle && primary?.unconfirmed === true;

		const bucket = waits ? "waiting" : isFinished ? "finished" : "inProgress";

		const row: TeamJobRow = {
			key: group.key,
			title,
			...(claim && !closed && { progress: progressLabel(claim) }),
			...(subtitle ? { subtitle } : {}),
			...(unconfirmed ? { unconfirmed: true as const } : {}),
			...(group.issueNumber === undefined
				? {}
				: { issueNumber: group.issueNumber }),
			issueUrl: issueSummary?.url ?? (claim && claimIssueUrl(claim, progress?.project, github.issue)),
			agentTitles: showAgentLine ? groupAgents.map((agent) => agent.title) : [],
			runsOn: jobPlaces(groupAgents),
			pullRequests,
			provider: primary?.provider,
			glyphState: primary && glyphStateOf(groupAgents, waits),
			waits,
			working,
			...(atMs === undefined ? {} : { atMs }),
			selectKey: primary?.selectKey,
			bucket,
		};

		if (bucket === "finished") finished.push(row);
		else if (bucket === "waiting") waiting.push(row);
		else inProgress.push(row);
	}

	const byRecent = (left: TeamJobRow, right: TeamJobRow) =>
		Number(left.atMs === undefined) - Number(right.atMs === undefined) ||
		(right.atMs ?? 0) - (left.atMs ?? 0);

	waiting.sort(byRecent);
	inProgress.sort(byRecent);
	finished.sort(byRecent);

	return { waiting, inProgress, finished };
}
