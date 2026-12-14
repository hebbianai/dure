import {
	createDiffReviewTarget,
	diffReviewSnapshot,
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
} from "@/lib/scm/diff/remoteDiffReview";
import { unansweredFailure } from "@/lib/scm/desktopGit";
import { GitHostUnreachable, sshHostExec } from "@/lib/scm/history/git";
import { syncCurrentDiffReviewTargets } from "@/lib/scm/review/diffReviewRetention";

/** What a Diff pane asks to review. */
interface DiffReviewRequest {
	readonly reviewId: string;
	/** The worktree, or a folder inside it. */
	readonly path: string;
	readonly sourceSessionId?: string;
	readonly feedbackAgentId?: string;
}

/** Captured SSH review targets this window still reads, by review id. */
const MAX_REMOTE_TARGETS = 128;
const remoteTargets = new Map<string, Promise<ReviewTargetRecordV1>>();

async function readOnHost(sshHostId: string, command: string): Promise<string> {
	const result = await sshHostExec(sshHostId, command);
	if (result.code !== 0) {
		throw new Error(
			(result.stderr || result.stdout).trim() ||
				`git exited with status ${result.code}`,
		);
	}
	return result.stdout;
}

async function captureRemoteTarget(
	sshHostId: string,
	request: DiffReviewRequest,
): Promise<ReviewTargetRecordV1> {
	if (!request.path.trim()) {
		throw new Error("No working directory is available for the diff");
	}
	const captured = parseRemoteReviewTarget(
		await readOnHost(sshHostId, remoteReviewTargetCommand(request.path)),
	);
	return {
		reviewId: request.reviewId,
		...captured,
		sourceSessionId: request.sourceSessionId ?? null,
		feedbackAgentId: request.feedbackAgentId ?? null,
		createdAtMs: Date.now(),
	};
}

/** The review's target, captured by its first read; concurrent first reads
 * share one capture, and a failed capture is tried again by the next read. */
function remoteTarget(
	sshHostId: string,
	request: DiffReviewRequest,
): Promise<ReviewTargetRecordV1> {
	const known = remoteTargets.get(request.reviewId);
	if (known) {
		remoteTargets.delete(request.reviewId);
		remoteTargets.set(request.reviewId, known);
		return known;
	}
	const capture = captureRemoteTarget(sshHostId, request);
	remoteTargets.set(request.reviewId, capture);
	for (const reviewId of remoteTargets.keys()) {
		if (remoteTargets.size <= MAX_REMOTE_TARGETS) break;
		remoteTargets.delete(reviewId);
	}
	capture.catch(() => {
		if (remoteTargets.get(request.reviewId) === capture) {
			remoteTargets.delete(request.reviewId);
		}
	});
	return capture;
}

/**
 * Reads one review: the files and the patch since the base its first read
 * captured, so a base branch that moves on does not change an open review.
 *
 * `sshHostId` is where git runs: `null` for this computer, where the backend
 * keeps the captured target with the layout that shows it, or the SSH Host
 * whose worktree it is, where this window keeps it in memory and the diff
 * reads through the remote reader over the same SSH route as the Source
 * Control pane.
 */
export async function readDiffReview(
	sshHostId: string | null,
	request: DiffReviewRequest,
): Promise<ReviewSnapshotV1> {
	if (sshHostId !== null) {
		const target = await remoteTarget(sshHostId, request);
		const snapshot = parseRemoteReviewSnapshot(
			await readOnHost(sshHostId, remoteReviewSnapshotCommand(target)),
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
	const target = await createDiffReviewTarget(request);
	// The pane parameter and target creation can complete in either order.
	// A second complete-root reconciliation makes the resulting target
	// active once both durable halves exist.
	syncCurrentDiffReviewTargets();
	return diffReviewSnapshot(target.reviewId);
}

/** A failed read as the Diff pane shows it: an SSH Host that couldn't be
 *  reached says so, anything else in the git reader's words. */
export function diffReviewFailureView(error: unknown): GitReadFailureView {
	return error instanceof GitHostUnreachable
		? unansweredFailure(error)
		: gitReadFailureView(error);
}
