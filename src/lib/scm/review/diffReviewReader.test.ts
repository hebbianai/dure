import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { withoutLocalGitOverrides } from "../../../../scripts/lib/git-environment.mjs";
import { setLang } from "@/lib/i18n";
import { diffReviewFailureView, readDiffReview } from "./diffReviewReader";

const mocks = vi.hoisted(() => ({
	sshExecOnce: vi.fn(),
	createDiffReviewTarget: vi.fn(),
	diffReviewSnapshot: vi.fn(),
	sync: vi.fn(),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	sshExecOnce: mocks.sshExecOnce,
	hostToOpts: (host: unknown) => host,
	createDiffReviewTarget: mocks.createDiffReviewTarget,
	diffReviewSnapshot: mocks.diffReviewSnapshot,
}));
vi.mock("@/store", () => ({
	useStore: {
		getState: () => ({ sshHosts: [{ id: "host-a", name: "Build box" }] }),
	},
}));
vi.mock("@/lib/scm/review/diffReviewRetention", () => ({
	syncCurrentDiffReviewTargets: mocks.sync,
}));

const environment = withoutLocalGitOverrides();
const roots: string[] = [];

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

beforeEach(() => {
	setLang("en");
	runOnThisComputer();
});

afterEach(() => {
	for (const root of roots.splice(0))
		rmSync(root, { recursive: true, force: true });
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
		git(dir, "checkout", "-q", "main");
		writeFileSync(join(dir, "main-only.txt"), "main\n");
		git(dir, "add", "main-only.txt");
		git(dir, "commit", "-q", "-m", "main moves");
		git(dir, "checkout", "-q", "feature");
		git(dir, "merge", "-q", "--no-edit", "main");

		const second = await readDiffReview("host-a", request);

		expect(second.target).toBe(first.target);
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

	it("shares one capture between overlapping first reads", async () => {
		const request = { reviewId: "review-ssh-overlap", path: worktree() };

		const [left, right] = await Promise.all([
			readDiffReview("host-a", request),
			readDiffReview("host-a", request),
		]);

		expect(left.target).toBe(right.target);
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
	it("reads through the backend's durable review target", async () => {
		const request = {
			reviewId: "review-local",
			path: "/repo",
			feedbackAgentId: "agent-1",
		};
		const snapshot = { target: { reviewId: "review-local" }, review: {} };
		mocks.createDiffReviewTarget.mockResolvedValue({
			reviewId: "review-local",
		});
		mocks.diffReviewSnapshot.mockResolvedValue(snapshot);

		await expect(readDiffReview(null, request)).resolves.toBe(snapshot);

		expect(mocks.createDiffReviewTarget).toHaveBeenCalledWith(request);
		expect(mocks.sync).toHaveBeenCalledOnce();
		expect(mocks.diffReviewSnapshot).toHaveBeenCalledWith("review-local");
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
	});
});
