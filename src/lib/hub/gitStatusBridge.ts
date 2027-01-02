/**
 * Answering a phone that asked what a session changed.
 *
 * The host cannot answer this itself. The phone sends an hmux session id, and
 * the table that turns one into a worktree path lives here — agents, projects
 * and spaces are this app's concepts, not hmux's. A second copy of that mapping
 * in Rust would, on the day the two drift, show the phone another repository's
 * changes on a screen that looks entirely correct.
 *
 * So this module is the mapping and nothing else: session id → location →
 * diffstat. It takes its dependencies as arguments so the mapping can be tested
 * without a repository, a window, or a phone.
 */

import type { AgentDiffStat, DiffFileStat } from "@/lib/ipc/diffReview";
import { t } from "@/lib/i18n";
import type { GitStatus } from "@/types";
import { gitReadErrorMessage } from "@/lib/scm/diff/gitReadFailure";

type HubGitStatusIntent =
	| { intent: "read" }
	| { intent: "write"; action_id: string; action: SourceControlAction };

/** Every repository change a phone may ask for. Mirrors the protocol enum. */
export type SourceControlAction =
	| { kind: "commit"; paths: string[]; message: string }
	| { kind: "discard"; paths: string[] };

/** What the host hands over when a phone asks. */
export type HubGitStatusDispatch = {
	request_id: string;
	session_id: string;
	want?: "changes";
} & HubGitStatusIntent;

/**
 * One changed file, in the shape the wire carries.
 *
 * `old_path` keeps the protocol's own field name: this object is handed to a
 * Tauri command that deserializes it straight into `GitFileChange`, and serde
 * matches by the declared name.
 */
interface HubGitFile {
	path: string;
	status: string;
	old_path?: string;
	added?: number;
	deleted?: number;
	/**
	 * This file has changes that are not committed yet.
	 *
	 * Absent means nobody compared against HEAD — the list itself is measured
	 * against the base branch, so a file committed on this branch stays in it.
	 * Folding absent into false would grey out every row on a laptop that did
	 * not answer; folding it into true would let somebody select a file with
	 * nothing to commit, and `git commit --only` refuses the whole selection.
	 */
	uncommitted?: boolean;
}

export interface HubGitStatusReply {
	files: HubGitFile[];
	/** The branch this worktree is on right now. */
	branch?: string;
	ahead?: number;
	behind?: number;
	baseRef?: string;
	/** Only a successful read can establish that the worktree is clean. */
	files_read?: boolean;
	/** Present only when the answer failed. The phone prints it as written. */
	detail?: string;
	/**
	 * The kind of refusal, for a caller that must branch rather than print.
	 *
	 * `session_elsewhere` means this window knows the session and cannot read
	 * it — the phone should ask that computer directly instead of giving up.
	 */
	code?: string;
}

/**
 * Where a session runs, as far as this window knows.
 *
 * `remote` is not a failure to find it — the laptop knows exactly which session
 * it is, and knows it cannot read that repository, because `agent_diff_stat`
 * runs `git` here. Telling somebody "그 세션을 못 찾았다" for a session standing
 * in their own sidebar sends them looking at the wrong computer.
 */
export type SessionLocation =
	| { readonly kind: "local"; readonly worktreePath: string }
	/**
	 * The session runs on a box this window reaches over SSH.
	 *
	 * `boxId` is the id this window published in its own sidebar layout, which
	 * is what the backend resolves the host from — taking it from anywhere else
	 * resolves to nothing and silently degrades every remote read back to a
	 * refusal. `workspaceId` is the one the runtime binding recorded when the
	 * session was created there; this window never invents either.
	 *
	 * Absent when the session is remote and this window has no host record for
	 * it — then there is genuinely nothing to ask, and the phone is told to try
	 * that box itself.
	 */
	| {
			readonly kind: "remote";
			readonly boxId?: string;
			readonly workspaceId?: string;
	  };

export interface HubGitStatusDeps {
	/** Where this session runs, or `undefined` if this window has no such session. */
	readonly locate: (sessionId: string) => SessionLocation | undefined;
	/**
	 * git's own answer for this worktree, read now.
	 *
	 * The branch and the ahead/behind counts come from here rather than from the
	 * pushed layout or from `agent_diff_stat`. The layout is a cache keyed on
	 * agent id — it holds nothing for a terminal pane, nothing for an agent made
	 * in an existing checkout, and a creation-time snapshot for the rest. And
	 * `agent_diff_stat` counts against the default branch's merge-base while the
	 * laptop's Source control counts against the upstream, so taking the counts
	 * from there would print two different "2 ahead"s on two screens the user
	 * reads side by side.
	 */
	readonly status: (worktreePath: string) => Promise<GitStatus>;
	/** The diffstat for a worktree. */
	readonly diffStat: (worktreePath: string) => Promise<AgentDiffStat>;
	readonly write: (worktreePath: string, action: SourceControlAction) => Promise<unknown>;
	/**
	 * Ask a box this window reaches over SSH about one of its sessions.
	 *
	 * The session is on another machine, but this window is paired with it — it
	 * is how the session got there — so the honest answer is to ask rather than
	 * to refuse. Rejects when this window cannot reach that box, which is a
	 * different fact from the box saying no; see `replyFor`.
	 */
	readonly remoteStatus: (
		boxId: string,
		sessionId: string,
		workspaceId: string,
		want: HubGitStatusDispatch["want"],
	) => Promise<RemoteGitStatus>;
	/** Hand the answer back to the round trip that is waiting for it. */
	readonly report: (requestId: string, reply: HubGitStatusReply) => Promise<unknown>;
}

/** What a box answered about one of its sessions. Mirrors the Tauri command. */
export interface RemoteGitStatus {
	kind: "read" | "not_versioned" | "unavailable";
	reason: string | null;
	branch: string | null;
	ahead: number | null;
	behind: number | null;
	baseRef: string | null;
	files: HubGitFile[];
	filesRead: boolean;
}

/**
 * A binary file has no line counts — not zero.
 *
 * `null` from the backend means "this is binary"; forwarding it as 0 would make
 * the phone draw `+0 −0`, which reads as "nothing changed" for a file that did.
 */
function fileOf(stat: DiffFileStat, uncommitted: ReadonlySet<string> | undefined): HubGitFile {
	return {
		path: stat.path,
		status: stat.status,
		// A rename's source is the half that says what moved and from where.
		...(stat.oldPath === null ? {} : { old_path: stat.oldPath }),
		...(stat.added === null ? {} : { added: stat.added }),
		...(stat.deleted === null ? {} : { deleted: stat.deleted }),
		// Absent when this backend never split committed work from local WIP.
		// `?? []` here would turn that silence into "nothing to commit" on every
		// row, and the phone would grey out a worktree full of edits.
		...(uncommitted === undefined ? {} : { uncommitted: uncommitted.has(stat.path) }),
	};
}

/**
 * Answer for a session running on a box this window reaches over SSH.
 *
 * # Why every failure here is still `session_elsewhere`
 *
 * The phone falls back to its own SSH connection on exactly that code. This
 * window can fail where the phone succeeds — the box may be absent from *this*
 * machine's `known_hosts`, and the key material is this machine's, not the
 * phone's. Minting a different code for a failure would close a road that works
 * today for a phone paired with that box. Only an answer the box actually
 * produced may say anything else.
 */
async function remoteReply(
	sessionId: string,
	location: Extract<SessionLocation, { kind: "remote" }>,
	want: HubGitStatusDispatch["want"],
	deps: HubGitStatusDeps,
): Promise<HubGitStatusReply> {
	const elsewhere: HubGitStatusReply = {
		files: [],
		detail: t("sessions.hubGitStatus.remoteUnavailable"),
		// A code rather than the sentence, so rewording the sentence cannot
		// silently remove the phone's fallback.
		code: "session_elsewhere",
	};
	// No host record, or a session created before the binding recorded its
	// workspace: there is genuinely nothing to ask with.
	if (location.boxId === undefined || location.workspaceId === undefined) return elsewhere;

	let answer: RemoteGitStatus;
	try {
		answer = await deps.remoteStatus(location.boxId, sessionId, location.workspaceId, want);
	} catch {
		return elsewhere;
	}
	if (answer.kind === "not_versioned") {
		return { files: [], detail: t("sessions.hubGitStatus.remote.not_versioned") };
	}
	if (answer.kind === "unavailable") {
		// The box answered, and said why. That is not the phone's cue to try the
		// box itself — it just did, through us.
		return {
			files: [],
			...(answer.branch ? { branch: answer.branch } : {}),
			detail: t(`sessions.hubGitStatus.remote.${answer.reason ?? "failed"}`),
			code: `remote_${answer.reason ?? "failed"}`,
		};
	}
	const facts = {
		...(answer.branch ? { branch: answer.branch } : {}),
		...(answer.ahead === null ? {} : { ahead: answer.ahead }),
		...(answer.behind === null ? {} : { behind: answer.behind }),
		...(answer.baseRef ? { baseRef: answer.baseRef } : {}),
	};
	return {
		files: answer.files,
		...facts,
		...(answer.filesRead ? { files_read: true } : {}),
	};
}

async function replyFor(
	dispatch: HubGitStatusDispatch,
	deps: HubGitStatusDeps,
): Promise<HubGitStatusReply> {
	const sessionId = dispatch.session_id;
	const want = dispatch.want;
	const location = deps.locate(sessionId);
	if (location === undefined) {
		return { files: [], detail: t("sessions.hubGitStatus.sessionMissing") };
	}
	if (dispatch.intent === "write") {
		// A repository on another box cannot be written to from here. The key
		// this laptop holds for it is a read-only forced command, and the phone's
		// own key is too — which is deliberate, not a gap to fill later.
		if (location.kind === "remote") {
			return { files: [], detail: t("sessions.hubScmWrite.remote"), code: "write_elsewhere" };
		}
		try {
			await deps.write(location.worktreePath, dispatch.action);
		} catch (error) {
			return { files: [], detail: gitReadErrorMessage(error), code: "write_failed" };
		}
		// The answer is the state the repository is now in, read the same way
		// the changes tab reads it — so the phone does not have to ask again
		// through a window that may have closed in between.
	}
	if (location.kind === "remote") {
		return await remoteReply(sessionId, location, want, deps);
	}
	// Two reads, together in time but independent in outcome. Asking git twice
	// about one worktree is cheap and bounded by taps on a phone; showing a
	// branch from one moment beside a file list from another is not.
	//
	// `allSettled`, not `all`: they answer different questions. A diffstat that
	// cannot resolve a base ref says nothing about which branch HEAD is on, and
	// letting it erase the branch is how the phone ends up saying "브랜치를 아직
	// 받지 못했습니다" about a worktree whose branch was read successfully one
	// line earlier.
	const [status, stat] = await Promise.allSettled([
		deps.status(location.worktreePath),
		deps.diffStat(location.worktreePath),
	]);

	const repo = status.status === "fulfilled" && status.value.isRepo ? status.value : undefined;
	const branchFacts = {
		// A detached HEAD reports no branch name. Absent is the honest answer;
		// the phone draws nothing rather than a made-up ref.
		...(repo?.branch.trim() ? { branch: repo.branch.trim() } : {}),
		...(repo === undefined ? {} : { ahead: repo.ahead, behind: repo.behind }),
	};

	if (stat.status === "rejected") {
		return { files: [], ...branchFacts, detail: gitReadErrorMessage(stat.reason) };
	}
	if (status.status === "rejected" && stat.value.files.length === 0) {
		// Nothing was read at all. An empty list here would be drawn as "clean",
		// which is a claim neither read supports.
		return { files: [], detail: gitReadErrorMessage(status.reason) };
	}
	// Which of those files still have something to commit. The list itself is
	// measured against the base branch, so a file committed on this branch is
	// still in it — and offering to commit that file would fail the whole
	// selection (`scm_write.rs` admits paths against this same comparison).
	//
	// `undefined` when this backend does not split the two, which is a third
	// answer and not "none": see `fileOf`.
	const worktreeFiles = stat.value.worktreeFiles;
	const uncommitted =
		worktreeFiles === undefined
			? undefined
			: new Set(worktreeFiles.map((file) => file.path));
	return {
		files: stat.value.files.map((file) => fileOf(file, uncommitted)),
		files_read: true,
		...branchFacts,
		...(stat.value.baseRef ? { baseRef: stat.value.baseRef } : {}),
	};
}

/**
 * Answer one request.
 *
 * Every failure becomes a refusal with a sentence rather than a throw: the
 * round trip on the other side is waiting, and a thrown error would leave the
 * phone staring at a spinner until the deadline. "This window does not know
 * that session", "it runs elsewhere" and "git could not be read" are different
 * things to a person, so they are different sentences.
 *
 * The report happens once, outside the work. Reporting inside the `try` would
 * mean a failing report is followed by a second report for the same request id
 * — and if that one fails too, the rejection escapes into the caller's `void`.
 */
export async function answerHubGitStatus(
	dispatch: HubGitStatusDispatch,
	deps: HubGitStatusDeps,
): Promise<void> {
	await deps.report(
		dispatch.request_id,
		await replyFor(dispatch, deps),
	);
}
