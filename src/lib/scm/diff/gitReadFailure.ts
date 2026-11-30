import { t } from "@/lib/i18n";

/**
 * The desktop git reader's own refusals, in a person's words.
 *
 * `src-tauri/src/diff.rs` reports them as `git_read:<code>` (the set lives in
 * `crates/dure-app/source-control/testdata/git-read-failures-v1.json`). git's
 * own refusals — "not a git repository", an unknown revision — travel as git's
 * words and are shown as they are. One table, so the diff pane and the phone
 * say the same thing about the same failure.
 */
const MESSAGE_KEYS = {
	reader_missing: "scm.gitRead.readerMissing",
	timed_out: "scm.gitRead.timedOut",
	output_too_large: "scm.gitRead.outputTooLarge",
	reader_failed: "scm.gitRead.readerFailed",
} as const;

export type GitReadFailure = keyof typeof MESSAGE_KEYS;

const FAILURES: ReadonlySet<string> = new Set(Object.keys(MESSAGE_KEYS));

function isGitReadFailure(code: string): code is GitReadFailure {
	return FAILURES.has(code);
}

/** Found anywhere in the text: a backend caller may prefix its own context. */
const TOKEN = /\bgit_read:([a-z_]+)/;

export function gitReadFailureOf(error: unknown): GitReadFailure | null {
	const code = TOKEN.exec(errorText(error))?.[1];
	return code !== undefined && isGitReadFailure(code) ? code : null;
}

/** What a person reads when a git read did not answer. */
export function gitReadErrorMessage(error: unknown): string {
	const failure = gitReadFailureOf(error);
	return failure === null ? errorText(error) : t(MESSAGE_KEYS[failure]);
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}
