// Cached desktop GitHub lookups for the Work Team tab (#2651):
// - issue titles and open/closed state fetched in one batched GraphQL call per
//   repository (`ghIssueSummaries`);
// - pull requests read through the existing `agentPullRequest` IPC reader in
//   `diffReview.ts` rather than a second `gh pr list` path.
// Both successes and failures wait for the next 5-minute refresh window.
import { useSyncExternalStore } from "react";
import {
	agentPullRequest,
	type ForgeReviewAnswer,
	type ForgeReviewRow,
} from "@/lib/ipc/diffReview";
import { type GitHubIssueSummary, ghIssueSummaries } from "@/lib/ipc/github";
import { pathKey } from "@/lib/files/paths";
import type { WorkClaimProgressV1 } from "@/lib/ipc/dureWorkClaims";
import type { Project } from "@/types";

export const TEAM_GITHUB_REFRESH_MS = 5 * 60_000;

export interface TeamBranchPullRequest {
	readonly number: number;
	readonly title: string;
	readonly state: "open" | "closed" | "merged";
	readonly url?: string;
	readonly checks?: ForgeReviewRow["checks"];
}

function normalizePrState(state: string): "open" | "closed" | "merged" {
	const upper = state.toUpperCase();
	if (upper === "MERGED") return "merged";
	if (upper === "CLOSED") return "closed";
	return "open";
}

function pullRequestFromForge(
	answer: ForgeReviewAnswer,
): TeamBranchPullRequest | null {
	if (answer.kind !== "open") return null;
	const { review } = answer;
	return {
		number: review.number,
		title: review.title,
		state: normalizePrState(review.state),
		...(review.url ? { url: review.url } : {}),
		checks: review.checks,
	};
}

/** Extracts a positive issue number from a claim's `issue` field: `"2651"`,
 * `"#2651"`, `"owner/repo#2651"`, or a GitHub issue URL. */
export function parseClaimIssueNumber(
	issue: string | undefined,
): number | undefined {
	if (!issue) return undefined;
	const trimmed = issue.trim();
	const direct = /^#?(\d+)$/.exec(trimmed);
	if (direct) {
		const num = Number.parseInt(direct[1], 10);
		return num > 0 ? num : undefined;
	}
	const qualified = /#(\d+)$/.exec(trimmed);
	if (qualified) {
		const num = Number.parseInt(qualified[1], 10);
		return num > 0 ? num : undefined;
	}
	const fromUrl = /\/issues\/(\d+)(?:[/?#].*)?$/.exec(trimmed);
	if (fromUrl) {
		const num = Number.parseInt(fromUrl[1], 10);
		return num > 0 ? num : undefined;
	}
	return undefined;
}

/** Claims identify a checkout by its common Git directory. */
export function claimRepositoryPath(repository: string) {
	return pathKey(repository).replace(/\/\.git$/, "");
}

type ClaimProject = Pick<Project, "path" | "repositoryKey" | "kind">;

export function claimCheckout(repository: string, project?: ClaimProject) {
	return project && pathKey(project.path) === claimRepositoryPath(repository) ? project : undefined;
}

/** Only use the lead's project origin when it names that repository, including over SSH. */
export function claimIssueUrl(
	claim: Pick<WorkClaimProgressV1, "issue" | "repository">,
	project?: ClaimProject,
	peekIssue?: WorkTeamGithubCache["peekIssue"],
): string | undefined {
	const number = parseClaimIssueNumber(claim.issue);
	if (!number || !Number.isSafeInteger(number)) return;
	const issue = claim.issue.trim();
	const explicit = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/issues\/\d+(?:[/?#].*)?$/i.exec(issue)
		?? /^([^/]+\/[^/]+)#\d+$/.exec(issue);
	const checkout = claimCheckout(claim.repository, project);
	if (!explicit && !/^#?\d+$/.test(issue)) return;
	const key = checkout?.repositoryKey ?? claim.repository;
	const slug = explicit?.[1] ?? /^github\.com\/(.+)$/i.exec(key)?.[1];
	if (slug && /^[\w-]+\/(?!\.{1,2}$)[\w.-]+$/.test(slug)) {
		return `https://github.com/${slug}/issues/${number}`;
	}
	if (checkout?.kind === "local" && !explicit) return peekIssue?.(checkout.path, number)?.url;
}

interface CacheEntry<T> {
	readonly value: T | null;
	readonly expiresAtMs: number;
}

export interface WorkTeamGithubCache {
	peekIssue(
		repoPath: string,
		number: number,
	): GitHubIssueSummary | null | undefined;
	peekPullRequest(
		repoPath: string,
		branch: string,
	): TeamBranchPullRequest | null | undefined;
	ensureIssues(repoPath: string, numbers: readonly number[]): Promise<void>;
	ensurePullRequest(
		repoPath: string,
		branch: string,
	): Promise<TeamBranchPullRequest | null>;
	subscribe(listener: () => void): () => void;
	getVersion(): number;
	clear(): void;
}

export function createWorkTeamGithubCache({
	fetchIssues = ghIssueSummaries,
	fetchPullRequest = async (repoPath: string, branch: string) =>
		pullRequestFromForge(await agentPullRequest(repoPath, branch)),
	now = () => Date.now(),
	ttlMs = TEAM_GITHUB_REFRESH_MS,
}: {
	fetchIssues?: (
		repoPath: string,
		numbers: readonly number[],
	) => Promise<ReadonlyMap<number, GitHubIssueSummary> | null>;
	fetchPullRequest?: (
		repoPath: string,
		branch: string,
	) => Promise<TeamBranchPullRequest | null>;
	now?: () => number;
	ttlMs?: number;
} = {}): WorkTeamGithubCache {
	const issues = new Map<string, CacheEntry<GitHubIssueSummary>>();
	const prs = new Map<string, CacheEntry<TeamBranchPullRequest>>();
	const inFlightIssues = new Map<string, Promise<void>>();
	const inFlightPrs = new Map<string, Promise<TeamBranchPullRequest | null>>();
	const listeners = new Set<() => void>();
	let version = 0;

	const notify = () => {
		version += 1;
		for (const listener of listeners) listener();
	};

	const issueKey = (repoPath: string, number: number) =>
		`${pathKey(repoPath)}\0${number}`;
	const prKey = (repoPath: string, branch: string) => `${repoPath}\0${branch}`;

	const isFresh = <T,>(
		store: Map<string, CacheEntry<T>>,
		key: string,
	): boolean => {
		const entry = store.get(key);
		return entry !== undefined && now() < entry.expiresAtMs;
	};

	return {
		peekIssue: (repoPath, number) => issues.get(issueKey(repoPath, number))?.value,
		peekPullRequest: (repoPath, branch) =>
			prs.get(prKey(repoPath, branch))?.value,
		async ensureIssues(repoPath, numbers) {
			const pendingWaits: Promise<void>[] = [];
			const toFetch: number[] = [];
			const seen = new Set<number>();

			for (const number of numbers) {
				if (!Number.isInteger(number) || number <= 0 || seen.has(number)) {
					continue;
				}
				seen.add(number);
				const key = issueKey(repoPath, number);
				if (isFresh(issues, key)) continue;
				const inFlight = inFlightIssues.get(key);
				if (inFlight) {
					pendingWaits.push(inFlight);
					continue;
				}
				toFetch.push(number);
			}

			if (toFetch.length > 0) {
				const batch = fetchIssues(repoPath, toFetch)
					.catch(() => null)
					.then((map) => {
						const expiresAtMs = now() + ttlMs;
						for (const number of toFetch) {
							const key = issueKey(repoPath, number);
							issues.set(key, {
								value: map?.get(number) ?? null,
								expiresAtMs,
							});
							inFlightIssues.delete(key);
						}
						notify();
					});
				for (const number of toFetch) {
					inFlightIssues.set(issueKey(repoPath, number), batch);
				}
				pendingWaits.push(batch);
			}

			if (pendingWaits.length > 0) await Promise.all(pendingWaits);
		},
		ensurePullRequest(repoPath, branch) {
			const key = prKey(repoPath, branch);
			if (isFresh(prs, key)) {
				return Promise.resolve(prs.get(key)?.value ?? null);
			}
			const existing = inFlightPrs.get(key);
			if (existing) return existing;
			const pending = fetchPullRequest(repoPath, branch)
				.catch(() => null)
				.then((value) => {
					prs.set(key, {
						value,
						expiresAtMs: now() + ttlMs,
					});
					inFlightPrs.delete(key);
					notify();
					return value;
				});
			inFlightPrs.set(key, pending);
			return pending;
		},
		subscribe(listener) {
			listeners.add(listener);
			return () => {
				listeners.delete(listener);
			};
		},
		getVersion: () => version,
		clear() {
			issues.clear();
			prs.clear();
			inFlightIssues.clear();
			inFlightPrs.clear();
			notify();
		},
	};
}

export const workTeamGithubCache = createWorkTeamGithubCache();

const noSubscription = () => () => {};
const noVersion = () => 0;

/** Follow Team's cached titles, links and closures without starting a lookup. */
export function useTeamGithubVersion(enabled = true) {
	const snapshot = enabled ? workTeamGithubCache.getVersion : noVersion;
	return useSyncExternalStore(enabled ? workTeamGithubCache.subscribe : noSubscription, snapshot, snapshot);
}
