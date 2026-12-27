import { execFileSync } from "node:child_process";
import {
	chmodSync,
	existsSync,
	mkdirSync,
	mkdtempSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "../../../../scripts/lib/git-environment.mjs";
import { allowProcessTestTime } from "@/test/processTests";
import { splitDiffSections } from "./diffSections";
import {
	parseRemoteReviewSnapshot,
	parseRemoteReviewTarget,
	remoteReviewSnapshotCommand,
	remoteReviewTargetCommand,
	remoteWorktreeRootCommand,
} from "./remoteDiffReview";

// The scripts under test run against real git repositories.
allowProcessTestTime();

// Inherited GIT_DIR / GIT_INDEX_FILE pointers must never reach the fixture
// or the scripts under test; both would otherwise touch the caller's checkout.
const environment = withoutLocalGitOverrides();
const scratch: string[] = [];

afterEach(() => {
	for (const dir of scratch.splice(0))
		rmSync(dir, { recursive: true, force: true });
});

function git(cwd: string, ...args: string[]) {
	return execFileSync("git", args, {
		cwd,
		encoding: "utf8",
		env: environment,
		stdio: ["ignore", "pipe", "pipe"],
	});
}

/** Runs a command the way an SSH Host's login shell would. */
function run(command: string): string {
	return execFileSync("sh", ["-c", command], {
		encoding: "utf8",
		env: environment,
		stdio: ["ignore", "pipe", "pipe"],
	});
}

/** The stderr of a command that must fail. */
function refusal(command: string): string {
	try {
		run(command);
	} catch (error) {
		return String((error as { stderr?: string }).stderr);
	}
	throw new Error("The command succeeded");
}

function temporary(prefix: string): string {
	const dir = mkdtempSync(join(tmpdir(), prefix));
	scratch.push(dir);
	return dir;
}

function repo(branch = "main"): string {
	const dir = temporary("dure-remote-diff-review-");
	git(dir, "init", "-q", "-b", branch);
	git(dir, "config", "user.email", "qa@example.com");
	git(dir, "config", "user.name", "QA");
	git(dir, "config", "commit.gpgsign", "false");
	writeFileSync(join(dir, "a.txt"), "one\n");
	writeFileSync(join(dir, "gone.txt"), "bye\n");
	git(dir, "add", "a.txt", "gone.txt");
	git(dir, "commit", "-q", "-m", "base");
	return dir;
}

type RemoteReviewTarget = ReturnType<typeof parseRemoteReviewTarget>;

const capture = (path: string) =>
	parseRemoteReviewTarget(run(remoteReviewTargetCommand(path)));
const snapshot = (target: RemoteReviewTarget) =>
	parseRemoteReviewSnapshot(run(remoteReviewSnapshotCommand(target)));

describe("remote diff review", () => {
	it("quotes every value instead of splicing it into the script", () => {
		const command = remoteReviewSnapshotCommand({
			worktreePath: "/srv/it's here",
			worktreeGitDir: "/srv/it's here/.git",
			baseRef: "main",
			baseCommitSha: "a".repeat(40),
			headCommitSha: "b".repeat(40),
		});
		expect(command.startsWith("sh -c '")).toBe(true);
		expect(
			command.endsWith(
				` dure-diff-review '/srv/it'\\''s here' '/srv/it'\\''s here/.git' '${"a".repeat(40)}'`,
			),
		).toBe(true);
	});

	it("reads what the branch and the working tree changed since the fork point, without writing the real index", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		writeFileSync(join(dir, "a.txt"), "one\ntwo\n");
		git(dir, "rm", "-q", "gone.txt");
		git(dir, "commit", "-q", "-am", "committed work");
		writeFileSync(join(dir, "a.txt"), "one\ntwo\nthree\n");
		writeFileSync(join(dir, "untracked.txt"), "new\nfile\n");
		writeFileSync(
			join(dir, "logo.png"),
			Buffer.from([0x89, 0x50, 0x4e, 0x47, 0, 1, 2, 0]),
		);
		writeFileSync(join(dir, "renamed src.txt"), "keep\n".repeat(20));
		git(dir, "add", "renamed src.txt");
		git(dir, "commit", "-q", "-m", "add rename source");
		git(dir, "mv", "renamed src.txt", "renamed dst.txt");
		const before = git(dir, "status", "--porcelain");

		const target = capture(dir);
		const read = snapshot(target);

		expect(target).toEqual({
			worktreePath: git(dir, "rev-parse", "--show-toplevel").trim(),
			worktreeGitDir: git(dir, "rev-parse", "--absolute-git-dir").trim(),
			baseRef: "main",
			baseCommitSha: git(dir, "merge-base", "main", "HEAD").trim(),
			headCommitSha: git(dir, "rev-parse", "HEAD").trim(),
		});
		const byPath = new Map(read.files.map((file) => [file.path, file]));
		expect(Object.fromEntries(byPath)).toEqual({
			"a.txt": {
				path: "a.txt",
				oldPath: null,
				added: 2,
				deleted: 0,
				status: "M",
			},
			"gone.txt": {
				path: "gone.txt",
				oldPath: null,
				added: 0,
				deleted: 1,
				status: "D",
			},
			"logo.png": {
				path: "logo.png",
				oldPath: null,
				added: null,
				deleted: null,
				status: "A",
			},
			"renamed dst.txt": {
				path: "renamed dst.txt",
				oldPath: null,
				added: 20,
				deleted: 0,
				status: "A",
			},
			"untracked.txt": {
				path: "untracked.txt",
				oldPath: null,
				added: 2,
				deleted: 0,
				status: "A",
			},
		});
		// One patch section per listed file, from the same private index.
		const sections = splitDiffSections(read.diff).filter(
			(section) => section.file !== null,
		);
		expect(sections.map((section) => section.file).sort()).toEqual(
			[...byPath.keys()].sort(),
		);
		expect(read.diff).toContain("+new\n+file\n");
		expect(read.diff).toMatch(/Binary files .*logo\.png differ/);
		expect(git(dir, "status", "--porcelain")).toBe(before);
	});

	it("keeps comparing against the captured fork point after the base branch moves in", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		writeFileSync(join(dir, "a.txt"), "one\nfeature\n");
		git(dir, "commit", "-q", "-am", "feature work");
		const target = capture(dir);

		git(dir, "checkout", "-q", "main");
		writeFileSync(join(dir, "main-only.txt"), "main\n");
		git(dir, "add", "main-only.txt");
		git(dir, "commit", "-q", "-m", "main moves");
		git(dir, "checkout", "-q", "feature");
		git(dir, "merge", "-q", "--no-edit", "main");

		expect(
			snapshot(target)
				.files.map((file) => file.path)
				.sort(),
		).toEqual(["a.txt", "main-only.txt"]);
		// A review opened now forks from the merged base and lists only a.txt.
		expect(snapshot(capture(dir)).files.map((file) => file.path)).toEqual([
			"a.txt",
		]);
	});

	it("reviews the whole worktree from a folder inside it", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		mkdirSync(join(dir, "src"));
		writeFileSync(join(dir, "src", "inner.txt"), "inner\n");
		writeFileSync(join(dir, "outer.txt"), "outer\n");

		const target = capture(join(dir, "src"));

		expect(target.worktreePath).toBe(
			git(dir, "rev-parse", "--show-toplevel").trim(),
		);
		expect(
			snapshot(target)
				.files.map((file) => file.path)
				.sort(),
		).toEqual(["outer.txt", "src/inner.txt"]);
	});

	it("keeps the local patch-header shape whatever the repository configured", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		git(dir, "config", "diff.noprefix", "true");
		git(dir, "config", "core.quotepath", "true");
		writeFileSync(join(dir, "노트.txt"), "hello\n");

		const read = snapshot(capture(dir));

		expect(read.files.map((file) => file.path)).toEqual(["노트.txt"]);
		expect(read.diff).toContain("diff --git a/노트.txt b/노트.txt");
		expect(splitDiffSections(read.diff).map((section) => section.file)).toEqual(
			["노트.txt"],
		);
	});

	it("runs no program the repository names for diffs or file monitoring", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		const marker = join(temporary("dure-remote-diff-review-marker-"), "ran");
		const program = join(
			temporary("dure-remote-diff-review-program-"),
			"program.sh",
		);
		writeFileSync(program, `#!/bin/sh\ntouch '${marker}'\n`);
		chmodSync(program, 0o755);
		git(dir, "config", "diff.external", program);
		git(dir, "config", "core.fsmonitor", program);
		writeFileSync(join(dir, "a.txt"), "one\nchanged\n");

		const read = snapshot(capture(dir));

		expect(read.diff).toContain("+changed\n");
		expect(existsSync(marker)).toBe(false);
	});

	it("refuses a worktree that moved or became another checkout instead of answering for it", () => {
		const dir = repo();
		git(dir, "checkout", "-q", "-b", "feature");
		mkdirSync(join(dir, "src"));
		const target = capture(dir);

		expect(
			refusal(
				remoteReviewSnapshotCommand({
					...target,
					worktreePath: join(dir, "src"),
				}),
			),
		).toContain("git_read:worktree_replaced");
		expect(
			refusal(
				remoteReviewSnapshotCommand({
					...target,
					worktreeGitDir: "/elsewhere/.git",
				}),
			),
		).toContain("git_read:worktree_replaced");
		expect(
			refusal(
				remoteReviewSnapshotCommand({
					...target,
					baseCommitSha: "f".repeat(40),
				}),
			),
		).toContain("git_read:base_commit_missing");
	});

	it("names a missing folder, a folder outside Git and a missing base branch", () => {
		const outside = temporary("dure-remote-diff-review-plain-");
		expect(
			refusal(remoteReviewTargetCommand(join(outside, "missing"))),
		).toContain("git_read:directory_missing");
		expect(refusal(remoteReviewTargetCommand(outside))).toContain(
			"git_read:not_versioned",
		);
		expect(refusal(remoteReviewTargetCommand(repo("topic")))).toMatch(
			/base branch/,
		);
	});

	it("refuses a cut or malformed answer instead of showing part of a change", () => {
		const sha = "a".repeat(40);
		expect(() =>
			parseRemoteReviewTarget(`@target 5\n/r\0/r/.git\0main\0${sha}\0`),
		).toThrow(/Incomplete/);
		expect(() =>
			parseRemoteReviewTarget(`@target 5\n/r\0/r/.git\0main\0nope\0${sha}\0`),
		).toThrow(/Invalid/);
		expect(() =>
			parseRemoteReviewSnapshot(
				"@files 1\n1\t0\ta.txt\0@diff 3\ndiff --git a/a.txt b/a.txt\n",
			),
		).toThrow(/Incomplete/);
		expect(parseRemoteReviewSnapshot("@files 0\n@diff 0\n")).toEqual({
			files: [],
			diff: "",
		});
	});
});

describe("remote worktree root probe", () => {
	it("prints the worktree root from a folder inside it, base branch or not", () => {
		const dir = repo("topic");
		mkdirSync(join(dir, "src"));

		expect(run(remoteWorktreeRootCommand(join(dir, "src")))).toBe(
			git(dir, "rev-parse", "--show-toplevel"),
		);
	});

	it("names a missing folder and a folder outside Git", () => {
		const outside = temporary("dure-remote-diff-review-plain-");
		expect(
			refusal(remoteWorktreeRootCommand(join(outside, "missing"))),
		).toContain("git_read:directory_missing");
		expect(refusal(remoteWorktreeRootCommand(outside))).toContain(
			"git_read:not_versioned",
		);
	});
});
