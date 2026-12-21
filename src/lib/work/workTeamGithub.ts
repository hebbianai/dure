// Cached desktop `gh` lookups for the Work Team tab (#2651): issue titles and
// open/closed state, plus pull requests matched strictly by head branch.
import {
	type GitHubBranchPullRequest,
	type GitHubIssueSummary,
	ghIssueSummary,
	ghPullRequestForBranch,
} from "@/lib/ipc/github";

const ISSUE_CACHE_TTL_MS = 60_000;
const FAILURE_CACHE_TTL_MS = 30_000;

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

interface CacheEntry<T> {
	readonly value: T | null;
	readonly expiresAtMs: number;
}

export interface WorkTeamGithubCache {
	peekIssue(repoPath: string, number: number): GitHubIssueSummary | null | undefined;
	peekPullRequest(repoPath: string, branch: string): GitHubBranchPullRequest | null | undefined;
	ensureIssue(repoPath: string, number: number): Promise<GitHubIssueSummary | null>;
	ensurePullRequest(repoPath: string, branch: string): Promise<GitHubBranchPullRequest | null>;
	subscribe(listener: () => void): () => void;
	getVersion(): number;
	clear(): void;
}

export function createWorkTeamGithubCache({
	fetchIssue = ghIssueSummary,
	fetchPullRequest = ghPullRequestForBranch,
	now = Date.now,
	successTtlMs = ISSUE_CACHE_TTL_MS,
	failureTtlMs = FAILURE_CACHE_TTL_MS,
}: {
	fetchIssue?: (repoPath: string, number: number) => Promise<GitHubIssueSummary | null>;
	fetchPullRequest?: (repoPath: string, branch: string) => Promise<GitHubBranchPullRequest | null>;
	now?: () => number;
	successTtlMs?: number;
	failureTtlMs?: number;
} = {}): WorkTeamGithubCache {
	const issues = new Map<string, CacheEntry<GitHubIssueSummary>>();
	const prs = new Map<string, CacheEntry<GitHubBranchPullRequest>>();
	const inFlightIssues = new Map<string, Promise<GitHubIssueSummary | null>>();
	const inFlightPrs = new Map<string, Promise<GitHubBranchPullRequest | null>>();
	const listeners = new Set<() => void>();
	let version = 0;

	const notify = () => {
		version += 1;
		for (const listener of listeners) listener();
	};

	const issueKey = (repoPath: string, number: number) => `${repoPath}\0${number}`;
	const prKey = (repoPath: string, branch: string) => `${repoPath}\0${branch}`;

	const readValid = <T,>(
		store: Map<string, CacheEntry<T>>,
		key: string,
	): T | null | undefined => {
		const entry = store.get(key);
		if (!entry) return undefined;
		return entry.value;
	};

	const isFresh = <T,>(store: Map<string, CacheEntry<T>>, key: string): boolean => {
		const entry = store.get(key);
		return entry !== undefined && now() < entry.expiresAtMs;
	};

	return {
		peekIssue: (repoPath, number) => readValid(issues, issueKey(repoPath, number)),
		peekPullRequest: (repoPath, branch) => readValid(prs, prKey(repoPath, branch)),
		ensureIssue(repoPath, number) {
			const key = issueKey(repoPath, number);
			if (isFresh(issues, key)) {
				return Promise.resolve(issues.get(key)?.value ?? null);
			}
			const existing = inFlightIssues.get(key);
			if (existing) return existing;
			const pending = fetchIssue(repoPath, number)
				.catch(() => null)
				.then((value) => {
					issues.set(key, {
						value,
						expiresAtMs: now() + (value ? successTtlMs : failureTtlMs),
					});
					inFlightIssues.delete(key);
					notify();
					return value;
				});
			inFlightIssues.set(key, pending);
			return pending;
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
						expiresAtMs: now() + (value ? successTtlMs : failureTtlMs),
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
