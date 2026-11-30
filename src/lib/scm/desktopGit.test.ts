import { execFileSync, spawnSync } from "node:child_process";
import {
	mkdirSync,
	mkdtempSync,
	realpathSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { withoutLocalGitOverrides } from "../../../scripts/lib/git-environment.mjs";
import { t } from "@/lib/i18n";
import type { Project } from "@/types";
import {
	checkoutBranch,
	commitChanges,
	gitFailure,
	readCommitMeta,
	readCommitPatch,
	readFileDiff,
	readRepositoryRoot,
	runGitVerb,
	syncBranch,
} from "./desktopGit";

const ipc = vi.hoisted(() => ({ local: vi.fn(), ssh: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
	gitExecLocal: ipc.local,
	sshExecOnce: ipc.ssh,
	hostToOpts: (host: unknown) => host,
}));
vi.mock("@/store", () => ({
	useStore: { getState: () => ({ sshHosts: [{ id: "host-a" }] }) },
}));

// The app runs git with no terminal, no editor and none of the user's config.
const environment: NodeJS.ProcessEnv = {
	...withoutLocalGitOverrides(),
	GIT_CONFIG_GLOBAL: "/dev/null",
	GIT_CONFIG_NOSYSTEM: "1",
	GIT_TERMINAL_PROMPT: "0",
	TERM: "dumb",
};
for (const name of ["EDITOR", "VISUAL", "GIT_EDITOR"]) delete environment[name];

const roots: string[] = [];
afterEach(() => {
	for (const root of roots.splice(0))
		rmSync(root, { recursive: true, force: true });
	vi.clearAllMocks();
});

function exec(command: string, args: string[]) {
	const child = spawnSync(command, args, {
		env: environment,
		encoding: "utf8",
	});
	if (child.error) throw child.error;
	return {
		stdout: child.stdout,
		stderr: child.stderr,
		code: child.status ?? -1,
	};
}

/** Runs git in a fixture directly — the test's own hands, not the product's. */
function git(root: string, ...args: string[]): string {
	return execFileSync("git", ["-C", root, ...args], {
		env: environment,
		encoding: "utf8",
		stdio: "pipe",
	}).trim();
}

function configure(root: string) {
	git(root, "config", "user.name", "Verb fixture");
	git(root, "config", "user.email", "verbs@example.invalid");
	git(root, "config", "commit.gpgSign", "false");
	git(root, "config", "core.hooksPath", join(root, "no-hooks"));
}

function scratch(): string {
	const root = mkdtempSync(join(tmpdir(), "dure-desktop-git-"));
	roots.push(root);
	return realpathSync(root);
}

/** A repository with one commit of `a.txt`, published to a bare `origin`. */
function repository(): { root: string; origin: string } {
	const base = scratch();
	const origin = join(base, "origin.git");
	const root = join(base, "work");
	execFileSync("git", ["init", "-q", "--bare", "-b", "main", origin], {
		env: environment,
	});
	execFileSync("git", ["init", "-q", "-b", "main", root], { env: environment });
	configure(root);
	writeFileSync(join(root, "a.txt"), "before\n");
	git(root, "add", ".");
	git(root, "commit", "-qm", "base");
	git(root, "remote", "add", "origin", origin);
	git(root, "push", "-q", "-u", "origin", "main");
	return { root, origin };
}

/** How a sync reports one failed step: the step's action, then git's text. */
function syncStepFailure(action: string, error: string): string {
	return t("scm.actions.failed", { action: t(action), error });
}

/** Another clone of `origin` that publishes one commit. */
function publishElsewhere(origin: string, branch = "main"): string {
	const other = join(scratch(), "other");
	execFileSync("git", ["clone", "-q", origin, other], { env: environment });
	configure(other);
	if (branch !== "main") git(other, "switch", "-q", "-c", branch);
	writeFileSync(join(other, "elsewhere.txt"), "elsewhere\n");
	git(other, "add", ".");
	git(other, "commit", "-qm", "elsewhere");
	git(other, "push", "-q", "-u", "origin", branch);
	return git(other, "rev-parse", "HEAD");
}

describe("gitFailure", () => {
	it("is null on success and git's own words otherwise", () => {
		expect(gitFailure({ code: 0, stdout: "", stderr: "warning" })).toBeNull();
		expect(
			gitFailure({ code: 1, stdout: "out", stderr: " fatal: no \n" }),
		).toBe("fatal: no");
		expect(gitFailure({ code: 1, stdout: " only stdout ", stderr: "" })).toBe(
			"only stdout",
		);
		expect(gitFailure({ code: 128, stdout: "", stderr: "" })).toBe("exit 128");
	});

	it("says it in one line and leaves out git's hints", () => {
		expect(
			gitFailure({
				code: 1,
				stdout: "",
				stderr: [
					"hint: Diverging branches can't be fast-forwarded, you need to either:",
					"hint:",
					"hint: \tgit merge --no-ff",
					"fatal: Not possible to fast-forward, aborting.",
					"",
				].join("\n"),
			}),
		).toBe("fatal: Not possible to fast-forward, aborting.");
		expect(
			gitFailure({
				code: 1,
				stdout: "",
				stderr:
					"remote: main is protected        \nTo origin.git\n ! [remote rejected] main -> main\n",
			}),
		).toBe(
			"remote: main is protected To origin.git ! [remote rejected] main -> main",
		);
		expect(
			gitFailure({ code: 1, stdout: "", stderr: "hint: only advice\n" }),
		).toBe("exit 1");
	});
});

describe("the git commands each verb runs", () => {
	// The argv the source-control components built inline before this module
	// owned them. These pin the decisions; the repository tests below show what
	// they do.
	const project: Project = {
		id: "p",
		name: "p",
		path: "/repo",
		kind: "local",
		isRepo: true,
	};
	async function argv(action: () => Promise<unknown>): Promise<string[][]> {
		const calls: string[][] = [];
		ipc.local.mockImplementation(async (_path: string, args: string[]) => {
			calls.push(args);
			return { code: 0, stdout: "", stderr: "" };
		});
		await action();
		return calls;
	}

	it.each([
		["fetch", ["fetch", "--all", "--prune"]],
		["backgroundFetch", ["fetch", "--quiet", "--prune"]],
		["pull", ["pull"]],
		["pullFastForward", ["pull", "--ff-only"]],
		["pullRebase", ["pull", "--rebase"]],
		["push", ["push"]],
		["forcePush", ["push", "--force-with-lease"]],
		["stash", ["stash", "push", "-u"]],
		["stashPop", ["stash", "pop"]],
		["undoLastCommit", ["reset", "--soft", "HEAD~1"]],
	] as const)("%s", async (verb, args) => {
		expect(await argv(() => runGitVerb(project, verb))).toEqual([args]);
	});

	it.each([
		[
			"commit",
			{ message: "m" },
			[
				["add", "-A"],
				["commit", "-m", "m"],
			],
		],
		[
			"commit staged",
			{ message: "m", stageAll: false },
			[["commit", "-m", "m"]],
		],
		[
			"amend",
			{ amend: true },
			[
				["add", "-A"],
				["commit", "--amend"],
			],
		],
		[
			"amend all",
			{ amend: true, message: "m" },
			[
				["add", "-A"],
				["commit", "--amend", "-m", "m"],
			],
		],
		[
			"signed off",
			{ message: "m", signoff: true },
			[
				["add", "-A"],
				["commit", "--signoff", "-m", "m"],
			],
		],
	] as const)("%s", async (_name, request, calls) => {
		expect(await argv(() => commitChanges(project, request))).toEqual(calls);
	});

	it("syncs by a fast-forward pull, then a push", async () => {
		expect(await argv(() => syncBranch(project))).toEqual([
			["pull", "--ff-only"],
			["push"],
		]);
	});

	it("pushes after a failed pull and reports every failed step under its action", async () => {
		const failing = (...failed: string[]) =>
			ipc.local.mockImplementation(async (_path: string, args: string[]) =>
				failed.includes(args[0])
					? { code: 1, stdout: "", stderr: `${args[0]} refused\n` }
					: { code: 0, stdout: "", stderr: "" },
			);
		const pull = syncStepFailure("scm.actions.pull", "pull refused");
		const push = syncStepFailure("scm.actions.push", "push refused");
		failing();
		expect(await syncBranch(project)).toBeNull();
		failing("pull");
		expect(await syncBranch(project)).toBe(pull);
		expect(ipc.local).toHaveBeenLastCalledWith("/repo", ["push"]);
		failing("push");
		expect(await syncBranch(project)).toBe(push);
		failing("pull", "push");
		expect(await syncBranch(project)).toBe(`${pull}\n${push}`);
	});

	it("checks out a local branch as is and a remote one as a tracking branch", async () => {
		expect(await argv(() => checkoutBranch(project, "topic"))).toEqual([
			["checkout", "topic"],
		]);
		expect(
			await argv(() => checkoutBranch(project, "origin/team/topic")),
		).toEqual([
			["checkout", "-B", "team/topic", "--track", "origin/team/topic"],
		]);
	});
});

describe.each(["local", "ssh"] as const)("%s repository", (kind) => {
	function project(path: string): Project {
		ipc.local.mockImplementation(async (cwd: string, args: string[]) =>
			exec("git", ["-C", cwd, ...args]),
		);
		// Run the exact remote shell command the product builds against the
		// disposable repository; no SSH host or credential is contacted.
		ipc.ssh.mockImplementation(async (_host: unknown, command: string) =>
			exec("sh", ["-c", command]),
		);
		return {
			id: "fixture",
			name: "fixture",
			path,
			kind,
			sshHostId: "host-a",
			isRepo: true,
		};
	}

	it("commits every change, tracked or not, with the message as typed", async () => {
		const { root } = repository();
		writeFileSync(join(root, "a.txt"), "after\n");
		writeFileSync(join(root, "new file.txt"), "new\n");
		const message = `fix: it's "quoted" -- 한글`;

		expect(
			gitFailure(await commitChanges(project(root), { message })),
		).toBeNull();

		expect(git(root, "log", "-1", "--format=%s")).toBe(message);
		expect(git(root, "status", "--porcelain")).toBe("");
	});

	it("commits only what is staged when told not to stage", async () => {
		const { root } = repository();
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "add", "a.txt");
		writeFileSync(join(root, "loose.txt"), "loose\n");

		const result = await commitChanges(project(root), {
			message: "staged",
			stageAll: false,
		});

		expect(gitFailure(result)).toBeNull();
		expect(git(root, "show", "--name-only", "--format=", "HEAD")).toBe("a.txt");
		expect(git(root, "status", "--porcelain")).toBe("?? loose.txt");
	});

	it("amends with a new message and signs it off", async () => {
		const { root } = repository();

		const result = await commitChanges(project(root), {
			amend: true,
			message: "renamed",
			signoff: true,
		});

		expect(gitFailure(result)).toBeNull();
		expect(git(root, "log", "--format=%s")).toBe("renamed");
		expect(git(root, "log", "-1", "--format=%b")).toBe(
			"Signed-off-by: Verb fixture <verbs@example.invalid>",
		);
	});

	it("undoes the last commit and keeps its changes staged", async () => {
		const { root } = repository();
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "second");

		expect(
			gitFailure(await runGitVerb(project(root), "undoLastCommit")),
		).toBeNull();

		expect(git(root, "log", "--format=%s")).toBe("base");
		expect(git(root, "diff", "--cached", "--name-only")).toBe("a.txt");
	});

	it("refuses to undo a repository's only commit and says why", async () => {
		const { root } = repository();

		expect(
			gitFailure(await runGitVerb(project(root), "undoLastCommit")),
		).toMatch(/HEAD~1/);

		expect(git(root, "log", "--format=%s")).toBe("base");
	});

	it("stashes untracked changes and pops them back", async () => {
		const { root } = repository();
		writeFileSync(join(root, "loose.txt"), "loose\n");
		const repo = project(root);

		expect(gitFailure(await runGitVerb(repo, "stash"))).toBeNull();
		expect(git(root, "status", "--porcelain")).toBe("");
		expect(gitFailure(await runGitVerb(repo, "stashPop"))).toBeNull();
		expect(git(root, "status", "--porcelain")).toBe("?? loose.txt");
	});

	it("syncs a branch that is only ahead by pushing it", async () => {
		const { root, origin } = repository();
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "ahead");

		expect(await syncBranch(project(root))).toBeNull();

		expect(git(origin, "rev-parse", "main")).toBe(
			git(root, "rev-parse", "HEAD"),
		);
	});

	it("syncs a branch that is only behind by fast-forwarding it", async () => {
		const { root, origin } = repository();
		const published = publishElsewhere(origin);

		expect(await syncBranch(project(root))).toBeNull();

		expect(git(root, "rev-parse", "HEAD")).toBe(published);
	});

	it("never merges a diverged branch and reports both refused steps", async () => {
		const { root, origin } = repository();
		const published = publishElsewhere(origin);
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "local");
		const local = git(root, "rev-parse", "HEAD");

		const report = (await syncBranch(project(root))) ?? "";

		const [pull, push, ...more] = report.split("\n");
		expect(more).toEqual([]);
		expect(pull.startsWith(syncStepFailure("scm.actions.pull", ""))).toBe(true);
		expect(pull).toMatch(/fast-forward/i);
		expect(push.startsWith(syncStepFailure("scm.actions.push", ""))).toBe(true);
		expect(push).toMatch(/rejected/);
		expect(report).not.toMatch(/hint:/);
		expect(git(root, "rev-parse", "HEAD")).toBe(local);
		expect(git(origin, "rev-parse", "main")).toBe(published);
	});

	it("reports a push the remote refuses after a pull that went through", async () => {
		const { root, origin } = repository();
		const hook = join(origin, "hooks", "pre-receive");
		writeFileSync(hook, "#!/bin/sh\necho 'main is protected' >&2\nexit 1\n", {
			mode: 0o755,
		});
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "ahead");

		const failure = (await syncBranch(project(root))) ?? "";

		expect(failure.startsWith(syncStepFailure("scm.actions.push", ""))).toBe(
			true,
		);
		expect(failure).toMatch(/main is protected/);
	});

	it("checks out a remote branch as a local branch that tracks it", async () => {
		const { root, origin } = repository();
		const published = publishElsewhere(origin, "feature");
		const repo = project(root);
		expect(gitFailure(await runGitVerb(repo, "fetch"))).toBeNull();

		expect(gitFailure(await checkoutBranch(repo, "origin/feature"))).toBeNull();

		expect(git(root, "rev-parse", "--abbrev-ref", "HEAD")).toBe("feature");
		expect(git(root, "rev-parse", "--abbrev-ref", "feature@{upstream}")).toBe(
			"origin/feature",
		);
		expect(git(root, "rev-parse", "HEAD")).toBe(published);
		expect(gitFailure(await checkoutBranch(repo, "main"))).toBeNull();
		expect(git(root, "rev-parse", "--abbrev-ref", "HEAD")).toBe("main");
	});

	it("shows a tracked file's change, an untracked file whole, and nothing for a missing file", async () => {
		const { root } = repository();
		const repo = project(root);
		expect(await readFileDiff(repo, "missing.txt")).toBe("");

		writeFileSync(join(root, "a.txt"), "after\n");
		writeFileSync(join(root, "sp ace.txt"), "new\n");

		const tracked = await readFileDiff(repo, "a.txt");
		expect(tracked).toContain("-before\n+after");
		const untracked = await readFileDiff(repo, "sp ace.txt");
		expect(untracked).toContain("new file mode");
		expect(untracked).toContain("+new");
	});

	it("reads a commit's message apart from its stat and patch", async () => {
		const { root } = repository();
		writeFileSync(join(root, "a.txt"), "after\n");
		git(
			root,
			"commit",
			"-qa",
			"-m",
			"subject line",
			"-m",
			"first body line\nsecond body line",
		);
		const hash = git(root, "rev-parse", "HEAD");
		const repo = project(root);

		expect(await readCommitMeta(repo, hash.slice(0, 8))).toEqual({
			hash,
			author: "Verb fixture",
			email: "verbs@example.invalid",
			date: expect.stringMatching(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/),
			relDate: expect.any(String),
			subject: "subject line",
			body: "first body line\nsecond body line",
		});
		const patch = await readCommitPatch(repo, hash);
		expect(patch).toMatch(/^ a\.txt \| 2 \+-$/m);
		expect(patch).toContain("diff --git a/a.txt b/a.txt");
		expect(patch).not.toContain("subject line");

		expect(await readCommitMeta(repo, "no-such-commit")).toBeNull();
		expect(await readCommitPatch(repo, "no-such-commit")).toMatch(
			/no-such-commit/,
		);
	});

	it("finds the repository root above a folder, and none outside a repository", async () => {
		const { root } = repository();
		const nested = join(root, "nested", "deeper");
		mkdirSync(nested, { recursive: true });

		expect(await readRepositoryRoot(project(nested))).toBe(root);
		expect(await readRepositoryRoot(project(scratch()))).toBeNull();
	});
});
