// Diff review of an SSH worktree: the same two steps as the local review
// (`src-tauri/src/diff.rs`), each one POSIX `sh` script and one SSH round
// trip. Opening a review captures its target: the worktree root and Git
// identity, the base branch, the fork point and HEAD. Every read after that
// compares against the captured fork point, so a base branch that moves on
// does not change an open review. Untracked files are intent-to-add on a
// private index copy, as locally; the real remote index is never written.

import type { CapturedReviewTargetV1, DiffFileStat } from "@/lib/ipc";
import { parseRawNumstat } from "@/lib/scm/diff/rawNumstat";
import {
	REMOTE_GIT_BASE_REF,
	REMOTE_GIT_PRELUDE,
	REMOTE_GIT_PRIVATE_INDEX,
	REMOTE_GIT_ROOT,
	RemoteGitOutput,
	remoteGitScriptCommand,
	sectionHeader,
} from "@/lib/scm/remoteGitScript";

/** One read of a captured review: the files and the patch, from the same
 * private index. */
interface RemoteReviewSnapshot {
	files: DiffFileStat[];
	diff: string;
}

const TARGET_SCRIPT = `${REMOTE_GIT_PRELUDE}${REMOTE_GIT_ROOT}${REMOTE_GIT_BASE_REF}gitdir=$(g rev-parse --absolute-git-dir) || exit 2
mb=$(g merge-base "$base" HEAD) || exit 4
head=$(g rev-parse --verify 'HEAD^{commit}') || exit 4
printf '@target 5\\n%s\\0%s\\0%s\\0%s\\0%s\\0' "$root" "$gitdir" "$base" "$mb" "$head"
`;

/** `$1` the captured root, `$2` its Git directory, `$3` the fork point. A
 * worktree that moved or became another checkout refuses the read rather
 * than answering for a different one. */
const SNAPSHOT_SCRIPT = `${REMOTE_GIT_PRELUDE}${REMOTE_GIT_ROOT}[ "$root" = "$1" ] || { printf 'The review worktree path changed: %s → %s\\n' "$1" "$root" >&2; exit 5; }
[ "$(g rev-parse --absolute-git-dir)" = "$2" ] || { echo 'The review worktree identity no longer matches' >&2; exit 5; }
[ "$(g rev-parse --verify --quiet "$3^{commit}")" = "$3" ] || { echo 'Could no longer find the review base commit' >&2; exit 5; }
${REMOTE_GIT_PRIVATE_INDEX}section files --raw --numstat -z -M "$3" || exit 7
d --no-color --no-ext-diff -M "$3" > "$out" || exit 8
printf '@diff %s\\n' "$(wc -l < "$out")"
cat "$out"
`;

/** Prints the root of the worktree holding `$1`, as `git rev-parse
 * --show-toplevel` does locally, with the same hardened git the review runs. */
const ROOT_SCRIPT = `${REMOTE_GIT_PRELUDE}${REMOTE_GIT_ROOT}printf '%s\\n' "$root"
`;

/** A full Git object id, SHA-1 or SHA-256. */
const OBJECT_ID = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

/** The command that prints the root of the worktree holding `path`, or
 * fails when it is in none: whether a folder can be reviewed at all. */
export function remoteWorktreeRootCommand(path: string): string {
	return remoteGitScriptCommand("dure-diff-review-root", ROOT_SCRIPT, [path]);
}

/** The command that captures a review of the worktree holding `path`. */
export function remoteReviewTargetCommand(path: string): string {
	return remoteGitScriptCommand("dure-diff-review-target", TARGET_SCRIPT, [
		path,
	]);
}

/** The command that reads a captured review. */
export function remoteReviewSnapshotCommand(
	target: CapturedReviewTargetV1,
): string {
	return remoteGitScriptCommand("dure-diff-review", SNAPSHOT_SCRIPT, [
		target.worktreePath,
		target.worktreeGitDir,
		target.baseCommitSha,
	]);
}

function section(output: RemoteGitOutput, name: string): string[] {
	const header = sectionHeader(output.line());
	if (header?.name !== name) throw new Error("Invalid remote diff review");
	return output.tokens(header.count);
}

export function parseRemoteReviewTarget(
	stdout: string,
): CapturedReviewTargetV1 {
	const output = new RemoteGitOutput(stdout);
	const [
		worktreePath = "",
		worktreeGitDir = "",
		baseRef = "",
		baseCommitSha = "",
		headCommitSha = "",
	] = section(output, "target");
	if (
		!worktreePath ||
		!worktreeGitDir ||
		!baseRef ||
		!OBJECT_ID.test(baseCommitSha) ||
		!OBJECT_ID.test(headCommitSha) ||
		!output.done
	) {
		throw new Error("Invalid remote diff review target");
	}
	return {
		worktreePath,
		worktreeGitDir,
		baseRef,
		baseCommitSha,
		headCommitSha,
	};
}

function lineCount(text: string): number {
	let lines = 0;
	for (
		let at = text.indexOf("\n");
		at !== -1;
		at = text.indexOf("\n", at + 1)
	) {
		lines += 1;
	}
	return lines;
}

/** Throws when the patch is shorter than the script said, so a cut answer is
 * never shown as the whole change. */
export function parseRemoteReviewSnapshot(
	stdout: string,
): RemoteReviewSnapshot {
	const output = new RemoteGitOutput(stdout);
	const files = parseRawNumstat(section(output, "files"));
	const header = sectionHeader(output.line());
	if (header?.name !== "diff") throw new Error("Invalid remote diff review");
	const diff = output.rest();
	if (lineCount(diff) !== header.count) {
		throw new Error("Incomplete remote git output");
	}
	return { files, diff };
}
