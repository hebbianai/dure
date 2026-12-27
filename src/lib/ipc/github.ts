// ipc/github — GitHub CLI (`gh`) invocation wrappers.
//
// Authentication stays with `gh` (no tokens stored in Dure). `invoke()`
// wrappers live in this directory (enforced by the architecture fitness gate).

import { invoke } from "@tauri-apps/api/core";

export interface GhExecOut {
	stdout: string;
	stderr: string;
	code: number;
	timedOut: boolean;
	missing: boolean;
}

/** Rust `ghx::GhExecOut` (serde snake_case) translated to camelCase. */
interface RawGhExecOut {
	stdout: string;
	stderr: string;
	code: number;
	timed_out: boolean;
	missing: boolean;
}

export const ghExec = async (
	args: string[],
	opts: { repo?: string; timeoutMs?: number } = {},
): Promise<GhExecOut> => {
	const raw = await invoke<RawGhExecOut>("gh_exec", {
		repo: opts.repo ?? null,
		args,
		timeoutMs: opts.timeoutMs ?? null,
	});
	return {
		stdout: raw.stdout,
		stderr: raw.stderr,
		code: raw.code,
		timedOut: raw.timed_out,
		missing: raw.missing,
	};
};

export interface GitHubIssueSummary {
	readonly number: number;
	readonly title: string;
	readonly closed: boolean;
	readonly url?: string;
}

const ISSUE_BATCH_LIMIT = 50;

/** Reads titles and open/closed state for a repository's claimed issue numbers
 * in one `gh api graphql` call per repository. Returns `null` when `gh` cannot
 * answer (offline, unauthenticated, or not a GitHub checkout); individual
 * missing issue numbers are simply omitted from the map. */
export async function ghIssueSummaries(
	repoPath: string,
	numbers: readonly number[],
): Promise<ReadonlyMap<number, GitHubIssueSummary> | null> {
	const unique = [...new Set(numbers)]
		.filter((n) => Number.isInteger(n) && n > 0)
		.sort((a, b) => a - b)
		.slice(0, ISSUE_BATCH_LIMIT);
	if (unique.length === 0) return new Map();

	const fields = unique
		.map((n) => `i${n}:issue(number:${n}){number title state url}`)
		.join(" ");
	const query = `query($owner:String!,$repo:String!){repository(owner:$owner,name:$repo){${fields}}}`;

	try {
		const out = await ghExec(
			[
				"api",
				"graphql",
				"-F",
				"owner=:owner",
				"-F",
				"repo=:repo",
				"-f",
				`query=${query}`,
			],
			{ repo: repoPath, timeoutMs: 12_000 },
		);
		if (out.missing || out.timedOut) return null;
		// GraphQL returns exit code 1 with partial `data.repository` when one
		// aliased issue number is NOT_FOUND, so inspect the payload before
		// treating a non-zero exit as a whole-repository failure.
		const parsed = JSON.parse(out.stdout) as {
			data?: { repository?: Record<string, unknown> | null };
		};
		const repo = parsed?.data?.repository;
		if (!repo || typeof repo !== "object") return null;

		const results = new Map<number, GitHubIssueSummary>();
		for (const n of unique) {
			const node = repo[`i${n}`];
			if (!node || typeof node !== "object") continue;
			const raw = node as Record<string, unknown>;
			if (
				typeof raw.number !== "number" ||
				typeof raw.title !== "string" ||
				typeof raw.state !== "string"
			) {
				continue;
			}
			results.set(raw.number, {
				number: raw.number,
				title: raw.title,
				closed: raw.state.toUpperCase() === "CLOSED",
				...(typeof raw.url === "string" ? { url: raw.url } : {}),
			});
		}
		return results;
	} catch {
		return null;
	}
}
