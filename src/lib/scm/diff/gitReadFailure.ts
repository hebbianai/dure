import { t } from "@/lib/i18n";

/**
 * The desktop git reader's refusals, in a person's words.
 *
 * `src-tauri/src/diff.rs` reports the ones it can name as `git_read:<code>`
 * (the set lives in
 * `crates/dure-app/source-control/testdata/git-read-failures-v1.json`). Any
 * other refusal is git's own text, which git words differently per locale and
 * version, so it is never the headline: a screen leads with a sentence of its
 * own and keeps git's words as the detail. One table, so the diff pane and the
 * phone say the same thing about the same failure.
 */
const MESSAGE_KEYS = {
	reader_missing: "scm.gitRead.readerMissing",
	reader_blocked: "panels.git.availability.blocked",
	timed_out: "scm.gitRead.timedOut",
	output_too_large: "scm.gitRead.outputTooLarge",
	reader_failed: "scm.gitRead.readerFailed",
	not_versioned: "scm.gitRead.notVersioned",
	directory_missing: "scm.gitRead.directoryMissing",
	worktree_replaced: "scm.gitRead.worktreeReplaced",
	base_commit_missing: "scm.gitRead.baseCommitMissing",
} as const;

export type GitReadFailure = keyof typeof MESSAGE_KEYS;

/** A failed read as a screen shows it: our sentence, then git's words when
 *  the refusal was not one we could name. */
export interface GitReadFailureView {
	message: string;
	detail: string | null;
}

const FAILURES: ReadonlySet<string> = new Set(Object.keys(MESSAGE_KEYS));

function isGitReadFailure(code: string): code is GitReadFailure {
	return FAILURES.has(code);
}

/** Found anywhere in the text: a backend caller may prefix its own context. */
const TOKEN = /\bgit_read:([a-z_]+)/;

/** The SSH route's own ceilings (`src-tauri/src/ssh/command.rs`). For a read on
 *  an SSH Host they are the same facts as the local reader's, so they read
 *  the same. */
const SSH_EXEC_TOKEN = /\bssh_exec_[a-z_]+/;
const SSH_EXEC_FAILURES: ReadonlyMap<string, GitReadFailure> = new Map<
	string,
	GitReadFailure
>([
	["ssh_exec_output_limit", "output_too_large"],
	["ssh_exec_timeout", "timed_out"],
]);

export function gitReadFailureOf(error: unknown): GitReadFailure | null {
	const text = errorText(error);
	const code = TOKEN.exec(text)?.[1];
	if (code !== undefined && isGitReadFailure(code)) return code;
	return SSH_EXEC_FAILURES.get(SSH_EXEC_TOKEN.exec(text)?.[0] ?? "") ?? null;
}

/** For a screen with room for a detail line (the diff pane). */
export function gitReadFailureView(error: unknown): GitReadFailureView {
	const failure = gitReadFailureOf(error);
	if (failure !== null) {
		return { message: t(MESSAGE_KEYS[failure]), detail: null };
	}
	const detail = errorText(error).trim();
	return {
		message: t("scm.gitRead.failed"),
		detail: detail === "" ? null : detail,
	};
}

/**
 * For a one-line answer (the phone's reply). A named refusal reads as our
 * sentence; anything else stays the backend's own words, which for the
 * desktop's write actions are already sentences of its own.
 */
export function gitReadErrorMessage(error: unknown): string {
	const failure = gitReadFailureOf(error);
	return failure === null ? errorText(error) : t(MESSAGE_KEYS[failure]);
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}
