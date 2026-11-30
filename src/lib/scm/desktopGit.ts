// The desktop's own git verbs and the reads its source-control window shows,
// for local and SSH repositories alike.
//
// The source-control surfaces (the sidebar pane and its window, the Git panel,
// the commit graph and the git actions menu) each built git argv and parsed
// git's output themselves, so changing a verb meant editing every component
// that ran it. Each verb now has one argv here, run through gitExec, which
// picks the local or SSH transport from the project.
//
// The paired phone does not come through here. agent_scm_write is its trust
// boundary: fixed argv, snapshot-validated paths, the commit message on stdin,
// and no reset, merge, rebase or force (see lib/ipc/diffReview.ts).

import { t } from "@/lib/i18n";
import type { ExecResult } from "@/lib/ipc";
import { gitExec } from "@/lib/scm/history/git";
import type { Project } from "@/types";

/** The verbs that are one fixed git command, by name. */
const VERB_ARGS = {
	/** Every remote, dropping branches deleted upstream. */
	fetch: ["fetch", "--all", "--prune"],
	/** The source-control window's periodic refresh of the graph's refs. */
	backgroundFetch: ["fetch", "--quiet", "--prune"],
	/** The repository's configured pull strategy (the Git panel's Pull). */
	pull: ["pull"],
	/** A pull that never creates a merge: it fast-forwards or fails. */
	pullFastForward: ["pull", "--ff-only"],
	pullRebase: ["pull", "--rebase"],
	push: ["push"],
	forcePush: ["push", "--force-with-lease"],
	stash: ["stash", "push", "-u"],
	stashPop: ["stash", "pop"],
	/** Uncommit HEAD and keep its changes staged. */
	undoLastCommit: ["reset", "--soft", "HEAD~1"],
} as const satisfies Record<string, readonly string[]>;

export type GitVerb = keyof typeof VERB_ARGS;

export function runGitVerb(
	project: Project,
	verb: GitVerb,
): Promise<ExecResult> {
	return gitExec(project, [...VERB_ARGS[verb]]);
}

/** What a failed git command said, as one line, or null when it succeeded.
 *  git's `hint:` lines are left out: they advise a terminal user (`git merge
 *  --no-ff`, `git config set advice…`) and bury what failed in a narrow pane. */
export function gitFailure(result: ExecResult): string | null {
	if (result.code === 0) return null;
	const said = (result.stderr || result.stdout)
		.split("\n")
		.filter((line) => !line.startsWith("hint:"))
		.join(" ")
		.replace(/\s+/g, " ")
		.trim();
	return said || `exit ${result.code}`;
}

export interface CommitRequest {
	/** Left out only by an amend, which then asks for an editor the app does
	 *  not have (#1085). */
	message?: string;
	/** Stage every change (`add -A`) first. Defaults to true. */
	stageAll?: boolean;
	amend?: boolean;
	signoff?: boolean;
}

/** Commit, staging every change first unless told otherwise. */
export async function commitChanges(
	project: Project,
	{ message, stageAll = true, amend = false, signoff = false }: CommitRequest,
): Promise<ExecResult> {
	// The commit's result is the answer: after a failed stage it fails too, or
	// commits what was already staged.
	if (stageAll) await gitExec(project, ["add", "-A"]);
	const args = ["commit"];
	if (amend) args.push("--amend");
	if (signoff) args.push("--signoff");
	if (message !== undefined) args.push("-m", message);
	return gitExec(project, args);
}

/** A sync's steps in the order they run, each with the action its failure is
 *  reported under. */
const SYNC_STEPS = [
	{ verb: "pullFastForward", action: "scm.actions.pull" },
	{ verb: "push", action: "scm.actions.push" },
] as const satisfies readonly { verb: GitVerb; action: string }[];

/** Fast-forward pull, then push. The push runs even when the pull fails.
 *  Returns every failed step in run order, one line each led by its action's
 *  name, or null when the sync went through. */
export async function syncBranch(project: Project): Promise<string | null> {
	const failures: string[] = [];
	for (const { verb, action } of SYNC_STEPS) {
		const error = gitFailure(await runGitVerb(project, verb));
		if (error)
			failures.push(t("scm.actions.failed", { action: t(action), error }));
	}
	return failures.length > 0 ? failures.join("\n") : null;
}

/** Check out a branch. A remote branch (`origin/x`) becomes local `x`
 *  tracking it, reset to the remote tip. */
export function checkoutBranch(
	project: Project,
	name: string,
): Promise<ExecResult> {
	const remote = "origin/";
	return gitExec(
		project,
		name.startsWith(remote)
			? ["checkout", "-B", name.slice(remote.length), "--track", name]
			: ["checkout", name],
	);
}

/** The top-level folder of the repository that holds `project.path`, or null
 *  when that folder is not in a repository. */
export async function readRepositoryRoot(
	project: Project,
): Promise<string | null> {
	const result = await gitExec(project, ["rev-parse", "--show-toplevel"]);
	return result.code === 0 ? result.stdout.trim() : null;
}

/** A read's text: its output, or what git said when it failed. */
function readText(result: ExecResult): string {
	return result.code === 0 ? result.stdout : result.stderr || result.stdout;
}

/** The working-tree change of one file against HEAD, as a patch. An untracked
 *  file has none, so it is shown whole as added. Empty when nothing changed. */
export async function readFileDiff(
	project: Project,
	path: string,
): Promise<string> {
	const tracked = await gitExec(project, ["diff", "HEAD", "--", path]);
	if (tracked.code !== 0 || tracked.stdout.trim()) return readText(tracked);
	// --no-index exits 1 whenever the files differ, so its output decides.
	const untracked = await gitExec(project, [
		"diff",
		"--no-index",
		"--",
		"/dev/null",
		path,
	]);
	return untracked.stdout.trim() ? untracked.stdout : "";
}

/** A commit's file stat and patch, without its message. */
export async function readCommitPatch(
	project: Project,
	hash: string,
): Promise<string> {
	return readText(
		await gitExec(project, ["show", "--format=", "--stat", "--patch", hash]),
	);
}

export interface CommitMeta {
	hash: string;
	author: string;
	email: string;
	/** `YYYY-MM-DD HH:MM` in the commit's own time zone. */
	date: string;
	relDate: string;
	subject: string;
	body: string;
}

const FIELD = "\x1f";

/** A commit's author, dates and message, or null when git cannot show it. */
export async function readCommitMeta(
	project: Project,
	hash: string,
): Promise<CommitMeta | null> {
	const result = await gitExec(project, [
		"show",
		"--no-patch",
		"--date=format:%Y-%m-%d %H:%M",
		"--format=%H%x1f%an%x1f%ae%x1f%ad%x1f%ar%x1f%s%x1f%b",
		hash,
	]);
	if (result.code !== 0) return null;
	const parts = result.stdout.replace(/\n+$/, "").split(FIELD);
	if (parts.length < 6) return null;
	const [full, author, email, date, relDate, subject, ...body] = parts;
	return {
		hash: full,
		author,
		email,
		date,
		relDate,
		subject,
		body: body.join(FIELD).trim(),
	};
}
