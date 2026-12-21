import {
	createDiffReviewTarget,
	diffReviewSnapshot,
	diffReviewTarget,
	probeGitWorktreeRoot,
	recordDiffReviewTarget,
	type ReviewSnapshotV1,
	type ReviewTargetRecordV1,
} from "@/lib/ipc";
import {
	type GitReadFailureView,
	gitReadFailureView,
} from "@/lib/scm/diff/gitReadFailure";
import {
	parseRemoteReviewSnapshot,
	parseRemoteReviewTarget,
	remoteReviewSnapshotCommand,
	remoteReviewTargetCommand,
	remoteWorktreeRootCommand,
} from "@/lib/scm/diff/remoteDiffReview";
import { unansweredFailure } from "@/lib/scm/desktopGit";
import {
	GitHostDisconnected,
	GitHostUnreachable,
	sshHostRead,
} from "@/lib/scm/history/git";
import {
	type DiffReviewCapability,
	diffReviewCapabilityFromGitProbe,
	type StandaloneDiffSource,
} from "@/lib/scm/review/diffReviewCapability";
import { syncCurrentDiffReviewTargets } from "@/lib/scm/review/diffReviewRetention";

/** What a Diff pane asks to review. */
interface DiffReviewRequest {
	readonly reviewId: string;
	/** The worktree, or a folder inside it. */
	readonly path: string;
	readonly sourceSessionId?: string;
	readonly feedbackAgentId?: string;
}

/** A review read on the Host, with the local reader's own size and time
 *  ceilings. */
const readOnHost = (sshHostId: string, command: string) =>
	sshHostRead(sshHostId, command, "git_read");

/** First captures still running, by review id, so overlapping first reads of
 *  a review share one capture. An entry goes as soon as its capture settles:
 *  the store keeps the target, and a failed capture is tried again by the
 *  next read. */
const capturing = new Map<string, Promise<ReviewTargetRecordV1>>();

function captureOnce(
	sshHostId: string | null,
	request: DiffReviewRequest,
): Promise<ReviewTargetRecordV1> {
	const running = capturing.get(request.reviewId);
	if (running) return running;
	const capture = captureTarget(sshHostId, request).finally(() =>
		capturing.delete(request.reviewId),
	);
	capturing.set(request.reviewId, capture);
	return capture;
}

/** The review's first read captures its target where its git runs: on this
 *  computer through the backend, or on the SSH Host, which the backend then
 *  records. Either way the first target recorded stays the review's. */
async function captureTarget(
	sshHostId: string | null,
	request: DiffReviewRequest,
): Promise<ReviewTargetRecordV1> {
	if (sshHostId === null) return createDiffReviewTarget(request);
	if (!request.path.trim()) {
		throw new Error("No working directory is available for the diff");
	}
	const captured = parseRemoteReviewTarget(
		await readOnHost(sshHostId, remoteReviewTargetCommand(request.path)),
	);
	return recordDiffReviewTarget({
		reviewId: request.reviewId,
		sshHostId,
		captured,
		sourceSessionId: request.sourceSessionId,
		feedbackAgentId: request.feedbackAgentId,
	});
}

/** Reads a captured review where its worktree is. */
async function readTarget(
	target: ReviewTargetRecordV1,
): Promise<ReviewSnapshotV1> {
	if (target.sshHostId === null) return diffReviewSnapshot(target.reviewId);
	const snapshot = parseRemoteReviewSnapshot(
		await readOnHost(target.sshHostId, remoteReviewSnapshotCommand(target)),
	);
	return {
		target,
		review: {
			worktreePath: target.worktreePath,
			baseRef: target.baseRef,
			mergeBase: target.baseCommitSha,
			...snapshot,
		},
	};
}

/**
 * Reads one review: the files and the patch since the base its first read
 * captured, so a base branch that moves on does not change an open review,
 * nor one the app restores after a restart.
 *
 * The app's store keeps every captured target with the layout that shows
 * it, and the target says where its worktree is. `sshHostId` is where a
 * review with no target yet captures one: `null` for this computer, or the
 * SSH Host whose worktree it is, read through the remote reader over the
 * same SSH route as the Source Control pane.
 */
export async function readDiffReview(
	sshHostId: string | null,
	request: DiffReviewRequest,
): Promise<ReviewSnapshotV1> {
	const target =
		(await diffReviewTarget(request.reviewId)) ??
		(await captureOnce(sshHostId, request));
	// The pane parameter and target creation can complete in either order.
	// A second complete-root reconciliation makes the resulting target
	// active once both durable halves exist.
	syncCurrentDiffReviewTargets();
	return readTarget(target);
}

/**
 * Whether a standalone session's folder can be reviewed: git finds a worktree
 * holding it, on the SSH Host the source names through the route the review
 * reads take, else on this computer. The answer is one line, so it asks
 * within the route's own budget, not a review read's. On a Host, a folder git
 * refuses or a Host that can't be reached rejects; the capability cache
 * counts any rejection as not available. The review checks again when it
 * opens.
 */
export async function probeDiffReviewSource(
	source: StandaloneDiffSource,
): Promise<DiffReviewCapability> {
	if (source.hostId) {
		const stdout = await sshHostRead(
			source.hostId,
			remoteWorktreeRootCommand(source.cwd),
		);
		return diffReviewCapabilityFromGitProbe({ code: 0, stdout });
	}
	return diffReviewCapabilityFromGitProbe(
		await probeGitWorktreeRoot(source.cwd),
	);
}

/** A failed read as the Diff pane shows it: an SSH Host that couldn't be
 *  reached says so, anything else in the git reader's words. */
export function diffReviewFailureView(error: unknown): GitReadFailureView {
	return error instanceof GitHostUnreachable ||
		error instanceof GitHostDisconnected
		? unansweredFailure(error)
		: gitReadFailureView(error);
}
