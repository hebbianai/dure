import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { withoutLocalGitOverrides } from "../../../../scripts/lib/git-environment.mjs";
import { setLang } from "@/lib/i18n";
import type { ReviewTargetRecordV1 } from "@/lib/ipc";
import { allowProcessTestTime } from "@/test/processTests";
import {
	diffReviewFailureView,
	probeDiffReviewSource,
	readDiffReview,
} from "./diffReviewReader";

const mocks = vi.hoisted(() => ({
	sshExecOnce: vi.fn(),
	createDiffReviewTarget: vi.fn(),
	diffReviewTarget: vi.fn(),
	recordDiffReviewTarget: vi.fn(),
	diffReviewSnapshot: vi.fn(),
	probeGitWorktreeRoot: vi.fn(),
	sync: vi.fn(),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	sshExecOnce: mocks.sshExecOnce,
	hostToOpts: (host: unknown) => host,
	createDiffReviewTarget: mocks.createDiffReviewTarget,
	diffReviewTarget: mocks.diffReviewTarget,
	recordDiffReviewTarget: mocks.recordDiffReviewTarget,
	diffReviewSnapshot: mocks.diffReviewSnapshot,
	probeGitWorktreeRoot: mocks.probeGitWorktreeRoot,
}));
vi.mock("@/store", () => ({
	useStore: {
		getState: () => ({ sshHosts: [{ id: "host-a", name: "Build box" }] }),
	},
}));
vi.mock("@/lib/scm/review/diffReviewRetention", () => ({
	syncCurrentDiffReviewTargets: mocks.sync,
}));

// Each review is read from a real git repository.
allowProcessTestTime();

const environment = withoutLocalGitOverrides();
const roots: string[] = [];

/** The app's review store, as `src-tauri/src/diff_review_store.rs` keeps
 *  it: it outlives a window, and the first target recorded for a review
 *  stays its target. */
const stored = new Map<string, ReviewTargetRecordV1>();

function keepTargetsInTheStore() {
	mocks.diffReviewTarget.mockImplementation(
		async (reviewId: string) => stored.get(reviewId) ?? null,
	);
	mocks.recordDiffReviewTarget.mockImplementation(
		async (input: {
			reviewId: string;
			sshHostId: string;
			captured: Omit<
				ReviewTargetRecordV1,
				| "reviewId"
				| "sshHostId"
				| "sourceSessionId"
				| "feedbackAgentId"
				| "createdAtMs"
			>;
			sourceSessionId?: string;
			feedbackAgentId?: string;
		}) => {
			const known = stored.get(input.reviewId);
			if (known) return known;
			const target: ReviewTargetRecordV1 = {
				reviewId: input.reviewId,
				sshHostId: input.sshHostId,
				...input.captured,
				sourceSessionId: input.sourceSessionId ?? null,
				feedbackAgentId: input.feedbackAgentId ?? null,
				createdAtMs: 1,
			};
			stored.set(input.reviewId, target);
			return target;
		},
	);
}

function git(cwd: string, ...args: string[]) {
	return execFileSync("git", args, {
		cwd,
		encoding: "utf8",
		env: environment,
		stdio: ["ignore", "pipe", "pipe"],
	});
}

/** A feature branch with one committed and one untracked change. */
function worktree(): string {
	const dir = mkdtempSync(join(tmpdir(), "dure-diff-review-reader-"));
	roots.push(dir);
	git(dir, "init", "-q", "-b", "main");
	git(dir, "config", "user.email", "qa@example.com");
	git(dir, "config", "user.name", "QA");
	git(dir, "config", "commit.gpgsign", "false");
	writeFileSync(join(dir, "a.txt"), "one\n");
	git(dir, "add", "a.txt");
	git(dir, "commit", "-q", "-m", "base");
	git(dir, "checkout", "-q", "-b", "feature");
	writeFileSync(join(dir, "a.txt"), "one\ntwo\n");
	git(dir, "commit", "-q", "-am", "feature work");
	writeFileSync(join(dir, "notes.txt"), "note\n");
	return dir;
}

/** The Host runs each command in its login shell; here that is a local `sh`. */
function runOnThisComputer() {
	mocks.sshExecOnce.mockImplementation(
		async (_opts: unknown, command: string) => {
			const child = spawnSync("sh", ["-c", command], {
				encoding: "utf8",
				env: environment,
			});
			return {
				stdout: child.stdout,
				stderr: child.stderr,
				code: child.status ?? -1,
			};
		},
	);
}

const captures = () =>
	mocks.sshExecOnce.mock.calls.filter(([, command]) =>
		String(command).includes("dure-diff-review-target"),
	).length;

/** main moves on and is merged into the feature branch. */
function moveAndMergeMain(dir: string) {
	git(dir, "checkout", "-q", "main");
	writeFileSync(join(dir, "main-only.txt"), "main\n");
	git(dir, "add", "main-only.txt");
	git(dir, "commit", "-q", "-m", "main moves");
	git(dir, "checkout", "-q", "feature");
	git(dir, "merge", "-q", "--no-edit", "main");
}

beforeEach(() => {
	setLang("en");
	runOnThisComputer();
	keepTargetsInTheStore();
});

afterEach(() => {
	for (const root of roots.splice(0))
		rmSync(root, { recursive: true, force: true });
	stored.clear();
	vi.clearAllMocks();
});

describe("readDiffReview on an SSH Host", () => {
	it("captures the review once and keeps reading against that base", async () => {
		const dir = worktree();
		const request = {
			reviewId: "review-ssh-pinned",
			path: dir,
			sourceSessionId: "session-1",
			feedbackAgentId: "agent-1",
		};

		const first = await readDiffReview("host-a", request);

		expect(first.target).toMatchObject({
			reviewId: "review-ssh-pinned",
			sshHostId: "host-a",
			worktreePath: git(dir, "rev-parse", "--show-toplevel").trim(),
			baseRef: "main",
			baseCommitSha: git(dir, "merge-base", "main", "HEAD").trim(),
			sourceSessionId: "session-1",
			feedbackAgentId: "agent-1",
		});
		expect(first.review).toMatchObject({
			worktreePath: first.target.worktreePath,
			baseRef: "main",
			mergeBase: first.target.baseCommitSha,
		});
		expect(first.review.files.map((file) => [file.path, file.status])).toEqual([
			["a.txt", "M"],
			["notes.txt", "A"],
		]);
		expect(first.review.diff).toContain("+note\n");

		// main moves on and is merged in; the open review still compares
		// against the fork point it captured.
		moveAndMergeMain(dir);

		const second = await readDiffReview("host-a", request);

		expect(second.target).toEqual(first.target);
		expect(second.review.files.map((file) => file.path)).toEqual([
			"a.txt",
			"main-only.txt",
			"notes.txt",
		]);
		expect(captures()).toBe(1);
		expect(mocks.createDiffReviewTarget).not.toHaveBeenCalled();
		// Every review read asks for the local reader's size and time ceilings.
		for (const call of mocks.sshExecOnce.mock.calls) {
			expect(call[2]).toBe("git_read");
		}
	});

	it("keeps the review's base across an app restart", async () => {
		const dir = worktree();
		const request = { reviewId: "review-ssh-restored", path: dir };
		const before = await readDiffReview("host-a", request);
		moveAndMergeMain(dir);
		const beforeRestart = await readDiffReview("host-a", request);

		// A restarted app is a new window: nothing of the old one's memory
		// is left, only the app's store.
		vi.resetModules();
		const restarted = await import("./diffReviewReader");
		const restored = await restarted.readDiffReview("host-a", request);

		expect(restored.target).toEqual(before.target);
		expect(restored.review.files).toEqual(beforeRestart.review.files);
		expect(restored.review.files.map((file) => file.path)).toContain(
			"main-only.txt",
		);
		expect(captures()).toBe(1);
		expect(mocks.sync).toHaveBeenCalledTimes(3);
	});

	it("reads a stored review on the Host it was captured on, before the pane knows its Host", async () => {
		const request = { reviewId: "review-ssh-early", path: worktree() };
		const captured = await readDiffReview("host-a", request);

		// Restored before the agents load: the pane says this computer.
		const restored = await readDiffReview(null, { ...request, path: "" });

		expect(restored.target).toEqual(captured.target);
		expect(restored.review.files).toEqual(captured.review.files);
		expect(mocks.createDiffReviewTarget).not.toHaveBeenCalled();
		expect(mocks.diffReviewSnapshot).not.toHaveBeenCalled();
		expect(captures()).toBe(1);
	});

	it("shares one capture between overlapping first reads", async () => {
		const request = { reviewId: "review-ssh-overlap", path: worktree() };

		const [left, right] = await Promise.all([
			readDiffReview("host-a", request),
			readDiffReview("host-a", request),
		]);

		expect(left.target).toBe(right.target);
		expect(stored.get("review-ssh-overlap")).toBe(left.target);
		expect(captures()).toBe(1);
	});

	it("says a Host could not be reached, and captures again on the next read", async () => {
		const request = { reviewId: "review-ssh-unreachable", path: worktree() };
		mocks.sshExecOnce.mockRejectedValueOnce("ssh connect: Connection refused");

		const failure = await readDiffReview("host-a", request).catch(
			(error: unknown) => error,
		);

		expect(diffReviewFailureView(failure)).toEqual({
			message: "Dure couldn't reach “Build box”.",
			detail: "ssh connect: Connection refused",
		});
		await expect(readDiffReview("host-a", request)).resolves.toMatchObject({
			review: { baseRef: "main" },
		});
		expect(captures()).toBe(2);
	});

	it("says the connection dropped when the Host disconnects mid-read", async () => {
		const request = { reviewId: "review-ssh-dropped", path: worktree() };
		await readDiffReview("host-a", request);
		mocks.sshExecOnce.mockRejectedValueOnce(
			"ssh_exec_connection_lost: Transport read: eof",
		);

		const failure = await readDiffReview("host-a", request).catch(
			(error: unknown) => error,
		);

		expect(diffReviewFailureView(failure)).toEqual({
			message: "The connection to “Build box” dropped.",
			detail: "Transport read: eof",
		});
	});

	it("says a change too large for the SSH route is too large, as locally", async () => {
		const request = { reviewId: "review-ssh-large", path: worktree() };
		await readDiffReview("host-a", request);
		mocks.sshExecOnce.mockRejectedValueOnce("ssh_exec_output_limit");

		const failure = await readDiffReview("host-a", request).catch(
			(error: unknown) => error,
		);

		expect(diffReviewFailureView(failure)).toEqual({
			message:
				"These changes are too large to show here. Review them with git diff in a terminal.",
			detail: null,
		});
	});

	it("names a folder git cannot read in the reader's words", async () => {
		const dir = mkdtempSync(join(tmpdir(), "dure-diff-review-reader-plain-"));
		roots.push(dir);

		const failure = await readDiffReview("host-a", {
			reviewId: "review-ssh-plain",
			path: dir,
		}).catch((error: unknown) => error);

		expect(diffReviewFailureView(failure)).toEqual({
			message: "This folder isn't a Git repository.",
			detail: null,
		});
	});

	it("asks no Host without a folder to review", async () => {
		await expect(
			readDiffReview("host-a", { reviewId: "review-ssh-no-path", path: " " }),
		).rejects.toThrow("No working directory is available for the diff");
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
	});
});

describe("readDiffReview on this computer", () => {
	const local = { reviewId: "review-local", sshHostId: null };

	it("captures through the backend's durable review target", async () => {
		const request = {
			reviewId: "review-local",
			path: "/repo",
			feedbackAgentId: "agent-1",
		};
		const snapshot = { target: local, review: {} };
		mocks.createDiffReviewTarget.mockResolvedValue(local);
		mocks.diffReviewSnapshot.mockResolvedValue(snapshot);

		await expect(readDiffReview(null, request)).resolves.toBe(snapshot);

		expect(mocks.createDiffReviewTarget).toHaveBeenCalledWith(request);
		expect(mocks.sync).toHaveBeenCalledOnce();
		expect(mocks.diffReviewSnapshot).toHaveBeenCalledWith("review-local");
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
	});

	it("reads a stored review here, whatever Host the pane names", async () => {
		const snapshot = { target: local, review: {} };
		mocks.diffReviewTarget.mockResolvedValue(local);
		mocks.diffReviewSnapshot.mockResolvedValue(snapshot);

		await expect(
			readDiffReview("host-a", { reviewId: "review-local", path: "/repo" }),
		).resolves.toBe(snapshot);

		expect(mocks.createDiffReviewTarget).not.toHaveBeenCalled();
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
		expect(mocks.diffReviewSnapshot).toHaveBeenCalledWith("review-local");
	});
});

describe("probeDiffReviewSource", () => {
	it("asks the SSH Host which worktree holds the folder within the route's own budget, never this computer", async () => {
		const dir = worktree();
		mkdirSync(join(dir, "src"));

		await expect(
			probeDiffReviewSource({ cwd: join(dir, "src"), hostId: "host-a" }),
		).resolves.toEqual({
			status: "available",
			worktreePath: git(dir, "rev-parse", "--show-toplevel").trim(),
		});
		expect(mocks.sshExecOnce).toHaveBeenCalledExactlyOnceWith(
			{ id: "host-a", name: "Build box" },
			expect.stringContaining(" dure-diff-review-root "),
		);
		expect(mocks.probeGitWorktreeRoot).not.toHaveBeenCalled();
	});

	it("refuses a folder outside Git on the Host", async () => {
		const dir = mkdtempSync(join(tmpdir(), "dure-diff-review-reader-plain-"));
		roots.push(dir);

		await expect(
			probeDiffReviewSource({ cwd: dir, hostId: "host-a" }),
		).rejects.toThrow("git_read:not_versioned");
	});

	it("asks this computer's git for a local folder", async () => {
		mocks.probeGitWorktreeRoot.mockResolvedValue({
			code: 0,
			stdout: "/repo\n",
			stderr: "",
		});

		await expect(probeDiffReviewSource({ cwd: "/repo/src" })).resolves.toEqual(
			{ status: "available", worktreePath: "/repo" },
		);
		expect(mocks.probeGitWorktreeRoot).toHaveBeenCalledWith("/repo/src");
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
	});
});
