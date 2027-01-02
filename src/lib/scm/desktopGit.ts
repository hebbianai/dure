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
import { gitPushWarning, type ExecResult, type PushMode, type PushWarning } from "@/lib/ipc";
import { useStore } from "@/store";
import { errorMessage } from "@/lib/payloadGuards";
import {
	GitHostDisconnected,
	GitHostUnreachable,
	gitExec,
} from "@/lib/scm/history/git";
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

/** The commit Undo Last Commit goes back to. */
const UNDO_TARGET = VERB_ARGS.undoLastCommit[2];

export type GitVerb = keyof typeof VERB_ARGS;

export interface PushReview {
	ask(warning: PushWarning | null | Promise<PushWarning | null>, force: boolean, changed: boolean): Promise<boolean>;
	progress?(phase: "checking" | "sending" | null): void;
	published(warning: PushWarning): void;
}

/** The answer lives only for this invocation. Compare full IDs, including
 * those beyond the three abbreviations the dialog has room for. */
async function push(
	project: Project,
	mode: PushMode,
	args: readonly string[],
	review?: PushReview,
): Promise<ExecResult | null> {
	const host = project.kind === "ssh"
		? useStore.getState().sshHosts.find((item) => item.id === project.sshHostId)
		: null;
	if (host === undefined) throw new Error(t("common.sshHostNotFound"));
	const force = mode === "forcePush";
	const inspect = () => {
		review?.progress?.("checking");
		return gitPushWarning(project.path, mode, host);
	};
	// Force push already needs confirmation. Open it while the first check
	// runs, and use that same result when comparing what the person saw.
	let warning = force ? inspect().catch(() => null) : await inspect();
	let changed = false;
	while (warning && (warning instanceof Promise || warning.visibility !== "internal")) {
		review?.progress?.(null);
		if (!review || !(await review.ask(warning, force, changed))) return null;
		const shown = await warning;
		const current = await inspect();
		warning = current;
		if (shown && current && shown.visibility === current.visibility &&
			shown.historyUnchecked === current.historyUnchecked &&
			shown.commits.length === current.commits.length &&
			shown.commits.every((id, index) => id === current.commits[index])) break;
		changed = true;
	}
	review?.progress?.("sending");
	const result = await gitExec(project, [...args]);
	if (result.code === 0 && warning?.visibility === "internal") review?.published(warning);
	return result;
}

export function runGitVerb(project: Project, verb: Exclude<GitVerb, PushMode>): Promise<ExecResult>;
export function runGitVerb(project: Project, verb: GitVerb, review: PushReview): Promise<ExecResult | null>;
export function runGitVerb(
	project: Project,
	verb: GitVerb,
	review?: PushReview,
): Promise<ExecResult | null> {
	if (verb === "push" || verb === "forcePush") return push(project, verb, VERB_ARGS[verb], review);
	return gitExec(project, [...VERB_ARGS[verb]]);
}

/** What a failed git command said, as one line, or null when it succeeded.
 *  These are git's own words, which git translates and rewords between
 *  versions: a screen shows them as the detail under a sentence of its own
 *  (GitActionFailure) and never decides anything from them. */
export function gitFailure(result: ExecResult): string | null {
	if (result.code === 0) return null;
	const said = (result.stderr || result.stdout).replace(/\s+/g, " ").trim();
	return said || `exit ${result.code}`;
}

/** A failed source-control action as the pane shows it: a sentence a person
 *  understands first, then what git said, one line per command that failed,
 *  or why git was never asked. */
export interface GitActionFailure {
	message: string;
	detail: string;
}

/** The sentence each action's failure leads with when nothing more specific
 *  is known about it. */
const ACTION_FAILED = {
	commit: "scm.commit.failed",
	undo: "scm.commit.undoFailed",
	sync: "scm.sync.failed",
	checkout: "scm.graph.checkoutFailed",
	/** Reading a checkout's status, which says nothing more specific when it
	 *  fails because the folder is gone or is no longer a repository. */
	status: "scm.status.unreadable",
} as const;

export type GitAction = keyof typeof ACTION_FAILED;

/** A one-command action's failure, or null when the command succeeded. */
export function actionFailure(
	action: GitAction,
	result: ExecResult,
): GitActionFailure | null {
	const detail = gitFailure(result);
	return detail === null ? null : { message: t(ACTION_FAILED[action]), detail };
}

/** A request git never answered, as a pane shows it. An SSH Host that
 *  couldn't be reached says so, with the backend's reason; anything else
 *  unexpected leads with `sentence` and shows its own words. */
export function unansweredFailure(
	error: unknown,
	sentence = t("common.failed"),
): GitActionFailure {
	if (error instanceof GitHostUnreachable) {
		return {
			message: t("scm.hostUnreachable", { host: error.host }),
			detail: error.reason,
		};
	}
	if (error instanceof GitHostDisconnected) {
		return {
			message: t("scm.hostDisconnected", { host: error.host }),
			detail: error.reason,
		};
	}
	return { message: sentence, detail: errorMessage(error) };
}

/** An action that failed before git could answer, such as an SSH Host that
 *  dropped the connection. */
export function actionError(
	action: GitAction,
	error: unknown,
): GitActionFailure {
	return unansweredFailure(error, t(ACTION_FAILED[action]));
}

export type CommitRequest = {
	/** Stage every change (`add -A`) first. Defaults to true. */
	stageAll?: boolean;
	signoff?: boolean;
} & (
	| { amend?: false; message: string }
	/** An amend with no message keeps the commit's own. */
	| { amend: true; message?: string }
);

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
	// git runs here with no terminal, so it must never be asked to open an
	// editor for the message: with none it fails, and a configured one would
	// block the command until closed (#1085).
	args.push(...(message === undefined ? ["--no-edit"] : ["-m", message]));
	return gitExec(project, args);
}

interface SyncStep {
	push?: boolean;
	args: readonly string[];
	/** The sentence for a failure this step can name, from git's exit status
	 *  or machine-readable output, never from its wording. */
	explain(project: Project, result: ExecResult): Promise<string | null>;
}

/** A sync's steps in run order. Git's advice is switched off for both: it
 *  tells a terminal user what to type, and the failures it covers are the ones
 *  the pane names in its own words. */
const SYNC_STEPS: readonly SyncStep[] = [
	{
		// A pull that never creates a merge: it fast-forwards or fails.
		args: ["-c", "advice.diverging=false", "pull", "--ff-only"],
		explain: async (project) =>
			(await hasDiverged(project)) ? "scm.sync.diverged" : null,
	},
	{
		// --porcelain reports each ref's outcome in a fixed, untranslated form.
		push: true,
		args: ["-c", "advice.pushUpdateRejected=false", "push", "--porcelain"],
		explain: async (_project, result) =>
			refusedForMissingCommits(result.stdout) ? "scm.sync.remoteAhead" : null,
	},
];

/** Fast-forward pull, then push. The push runs even when the pull fails. The
 *  first failed step decides the sentence (a push refused after a failed pull
 *  follows from the pull); every failed step's words are the detail. */
export async function syncBranch(
	project: Project,
	review?: PushReview,
): Promise<GitActionFailure | null> {
	let message: string | null = null;
	const said: string[] = [];
	for (const step of SYNC_STEPS) {
		const result = step.push
			? await push(project, "sync", step.args, review)
			: await gitExec(project, [...step.args]);
		if (!result) break;
		const detail = gitFailure(result);
		if (detail === null) continue;
		message ??= (await step.explain(project, result)) ?? ACTION_FAILED.sync;
		said.push(detail);
	}
	return message === null
		? null
		: { message: t(message), detail: said.join("\n") };
}

/** The branch and its upstream each have commits the other lacks. */
async function hasDiverged(project: Project): Promise<boolean> {
	const counts = await gitExec(project, [
		"rev-list",
		"--left-right",
		"--count",
		"HEAD...@{upstream}",
	]);
	if (counts.code !== 0) return false;
	const [ahead = 0, behind = 0] = counts.stdout.trim().split(/\s+/).map(Number);
	return ahead > 0 && behind > 0;
}

/** `push --porcelain` refused a ref (`!`) because the remote has commits the
 *  branch lacks: `fetch first`, or `non-fast-forward` once they are fetched. */
function refusedForMissingCommits(porcelain: string): boolean {
	return porcelain
		.split("\n")
		.some((line) =>
			/^!\t.*\((?:fetch first|non-fast-forward)\)$/.test(line.trimEnd()),
		);
}

/** Whether HEAD has a parent for Undo Last Commit to go back to. A
 *  repository's first commit has none. */
export async function canUndoLastCommit(project: Project): Promise<boolean> {
	const parent = await gitExec(project, [
		"rev-parse",
		"--verify",
		"--quiet",
		UNDO_TARGET,
	]);
	return parent.code === 0;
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
	if (tracked.code !== 0) {
		// Before the first commit even a staged file needs the whole-file diff.
		if (tracked.code !== 128) return readText(tracked);
		const head = await gitExec(project, ["rev-parse", "--verify", "--quiet", "HEAD"]);
		if (head.code !== 1) return readText(tracked);
	} else if (tracked.stdout.trim()) return tracked.stdout;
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
