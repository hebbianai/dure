import { execFileSync, spawnSync } from "node:child_process";
import {
	cpSync,
	mkdirSync,
	mkdtempSync,
	readFileSync,
	realpathSync,
	rmSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
	afterAll,
	afterEach,
	beforeAll,
	describe,
	expect,
	it,
	vi,
} from "vitest";
import { withoutLocalGitOverrides } from "../../../scripts/lib/git-environment.mjs";
import { t } from "@/lib/i18n";
import type { ExecResult } from "@/lib/ipc";
import { allowProcessTestTime } from "@/test/processTests";
import type { Project } from "@/types";
import {
	actionError,
	actionFailure,
	canUndoLastCommit,
	checkoutBranch,
	commitChanges,
	gitFailure,
	readCommitMeta,
	readCommitPatch,
	readFileDiff,
	readRepositoryRoot,
	runGitVerb,
	syncBranch,
	unansweredFailure,
} from "./desktopGit";

const ipc = vi.hoisted(() => ({ local: vi.fn(), ssh: vi.fn(), warning: vi.fn().mockResolvedValue(null) }));
vi.mock("@/lib/ipc", () => ({
	gitExecLocal: ipc.local,
	gitPushWarning: ipc.warning,
	sshExecOnce: ipc.ssh,
	hostToOpts: (host: unknown) => host,
}));
vi.mock("@/store", () => ({
	useStore: { getState: () => ({ sshHosts: [{ id: "host-a", name: "Build box" }] }) },
}));

// The repository tests run real git.
allowProcessTestTime();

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

// What `repository` hands out, built once: building it takes ten git commands,
// and every repository test below starts from one.
let template = "";
beforeAll(() => {
	template = realpathSync(mkdtempSync(join(tmpdir(), "dure-desktop-git-")));
	const origin = join(template, "origin.git");
	const root = join(template, "work");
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
});
afterAll(() => {
	if (template) rmSync(template, { recursive: true, force: true });
});

/** A repository with one commit of `a.txt`, published to a bare `origin`. */
function repository(): { root: string; origin: string } {
	const base = scratch();
	cpSync(template, base, { recursive: true });
	// The copy's remote and hooks path still name the folder it was copied from.
	const config = join(base, "work", ".git", "config");
	writeFileSync(
		config,
		readFileSync(config, "utf8").split(template).join(base),
	);
	return { root: join(base, "work"), origin: join(base, "origin.git") };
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

	it("says it in one line", () => {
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
	});

	it("leads an action's failure with its sentence and keeps git's words", () => {
		expect(
			actionFailure("undo", { code: 0, stdout: "", stderr: "" }),
		).toBeNull();
		expect(
			actionFailure("undo", { code: 128, stdout: "", stderr: "fatal: no\n" }),
		).toEqual({ message: t("scm.commit.undoFailed"), detail: "fatal: no" });
	});
});

describe("a request git never answered", () => {
	const reason = "connect build.example.test:22: Connection refused (os error 61)";
	const remote = {
		id: "p",
		name: "p",
		path: "/srv/repo",
		kind: "ssh",
		sshHostId: "host-a",
	} as Project;

	it("reviews on the same SSH host and never reuses a previous answer", async () => {
		const warning = { visibility: "unknown", commits: ["a".repeat(40)], count: 1 };
		ipc.warning.mockResolvedValueOnce(warning).mockResolvedValueOnce(warning).mockResolvedValueOnce(warning);
		ipc.ssh.mockResolvedValue({ code: 0, stdout: "", stderr: "" });
		const review = { ask: vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false), published: vi.fn() };
		await runGitVerb(remote, "push", review);
		expect(ipc.ssh).toHaveBeenCalledTimes(1);
		expect(ipc.warning).toHaveBeenCalledWith("/srv/repo", "push", expect.objectContaining({ id: "host-a" }));
		expect(await runGitVerb(remote, "push", review)).toBeNull();
		expect(review.ask).toHaveBeenCalledTimes(2);
		expect(ipc.ssh).toHaveBeenCalledTimes(1);
		expect(ipc.local).not.toHaveBeenCalled();
	});

	it("asks again if the same commits now have a confirmed new address", async () => {
		const warning = { visibility: "public", commits: ["a".repeat(40)], count: 1 };
		ipc.warning.mockResolvedValueOnce({ ...warning, historyUnchecked: true }).mockResolvedValueOnce(warning);
		ipc.ssh.mockResolvedValue({ code: 0, stdout: "", stderr: "" });
		const review = { ask: vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false), published: vi.fn() };
		expect(await runGitVerb(remote, "push", review)).toBeNull();
		expect(review.ask).toHaveBeenLastCalledWith(warning, false, true);
		expect(ipc.ssh).not.toHaveBeenCalled();
	});

	it("names the Host it couldn't reach and gives the backend's reason", async () => {
		ipc.ssh.mockRejectedValue(reason);

		const error = await syncBranch(remote).catch((failure: unknown) => failure);

		expect(actionError("sync", error)).toEqual({
			message: t("scm.hostUnreachable", { host: "Build box" }),
			detail: reason,
		});
		// The push isn't tried after a pull that couldn't reach the Host.
		expect(ipc.ssh).toHaveBeenCalledTimes(1);
	});

	it("says the connection dropped when the Host disconnects after git starts", async () => {
		ipc.ssh.mockRejectedValue("ssh_exec_connection_lost: Transport read: eof");

		const error = await syncBranch(remote).catch((failure: unknown) => failure);

		expect(actionError("sync", error)).toEqual({
			message: t("scm.hostDisconnected", { host: "Build box" }),
			detail: "Transport read: eof",
		});
	});

	it("leads anything else with the action's sentence, in its own words", () => {
		expect(actionError("commit", new Error("ipc closed"))).toEqual({
			message: t("scm.commit.failed"),
			detail: "ipc closed",
		});
		expect(unansweredFailure("ipc closed")).toEqual({
			message: t("common.failed"),
			detail: "ipc closed",
		});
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
		const review = { ask: vi.fn().mockResolvedValue(true), published: vi.fn() };
		expect(await argv(() => runGitVerb(project, verb, review))).toEqual([args]);
		expect(review.ask).toHaveBeenCalledTimes(verb === "forcePush" ? 1 : 0);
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
				["commit", "--amend", "--no-edit"],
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

	it("syncs by a fast-forward pull, then a push, with git's advice off", async () => {
		expect(await argv(() => syncBranch(project))).toEqual([
			["-c", "advice.diverging=false", "pull", "--ff-only"],
			["-c", "advice.pushUpdateRejected=false", "push", "--porcelain"],
		]);
	});

	it("reads why a sync failed from exit statuses and porcelain, not from git's words", async () => {
		const answer = (replies: Record<string, Partial<ExecResult>>) =>
			ipc.local.mockImplementation(async (_path: string, args: string[]) => ({
				code: 0,
				stdout: "",
				stderr: "",
				...replies[
					args.find((arg) => !arg.startsWith("-") && !arg.includes("=")) ?? ""
				],
			}));
		const refused = (stderr: string, stdout = "") => ({
			code: 1,
			stderr,
			stdout,
		});
		const pushRefused = (reason: string) =>
			refused(
				"error: failed to push some refs\n",
				`To origin\n!\trefs/heads/main:refs/heads/main\t[rejected] (${reason})\nDone\n`,
			);

		answer({});
		expect(await syncBranch(project)).toBeNull();

		answer({
			pull: refused("Schwerwiegend: Vorspulen nicht möglich\n"),
			"rev-list": { stdout: "1\t2\n" },
			push: pushRefused("non-fast-forward"),
		});
		expect(await syncBranch(project)).toEqual({
			message: t("scm.sync.diverged"),
			detail:
				"Schwerwiegend: Vorspulen nicht möglich\nerror: failed to push some refs",
		});
		expect(ipc.local).toHaveBeenLastCalledWith("/repo", [
			"-c",
			"advice.pushUpdateRejected=false",
			"push",
			"--porcelain",
		]);

		answer({ push: pushRefused("fetch first") });
		expect((await syncBranch(project))?.message).toBe(
			t("scm.sync.remoteAhead"),
		);

		// A push refused after a failed pull follows from the pull.
		answer({
			pull: refused("fatal: unable to access 'origin'\n"),
			"rev-list": { stdout: "0\t2\n" },
			push: pushRefused("fetch first"),
		});
		expect((await syncBranch(project))?.message).toBe(t("scm.sync.failed"));

		answer({
			push: refused(
				"remote: main is protected\n",
				"!\trefs/heads/main:refs/heads/main\t[remote rejected] (pre-receive hook declined)\n",
			),
		});
		expect(await syncBranch(project)).toEqual({
			message: t("scm.sync.failed"),
			detail: "remote: main is protected",
		});
	});

	it("offers Undo Last Commit only when HEAD has a parent", async () => {
		expect(await argv(() => canUndoLastCommit(project))).toEqual([
			["rev-parse", "--verify", "--quiet", "HEAD~1"],
		]);
		ipc.local.mockResolvedValue({ code: 1, stdout: "", stderr: "" });
		expect(await canUndoLastCommit(project)).toBe(false);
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

	it("preserves git diff errors when HEAD exists or diff fails with a non-128 exit", async () => {
		const calls: string[][] = [];
		ipc.local.mockImplementation(async (_path: string, args: string[]) => {
			calls.push(args);
			if (args[0] === "diff") {
				return { code: 128, stdout: "", stderr: "fatal: corrupt object\n" };
			}
			return { code: 0, stdout: "", stderr: "" };
		});
		expect(await readFileDiff(project, "a.txt")).toBe("fatal: corrupt object\n");
		expect(calls).toEqual([
			["diff", "HEAD", "--", "a.txt"],
			["rev-parse", "--verify", "--quiet", "HEAD"],
		]);

		calls.length = 0;
		ipc.local.mockImplementation(async (_path: string, args: string[]) => {
			calls.push(args);
			return { code: 2, stdout: "", stderr: "fatal: diff failed\n" };
		});
		expect(await readFileDiff(project, "a.txt")).toBe("fatal: diff failed\n");
		expect(calls).toEqual([["diff", "HEAD", "--", "a.txt"]]);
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

	it.each([
		["with no editor", null],
		["without running the configured editor", "false"],
	] as const)(
		"amends every change and keeps the commit's message %s",
		async (_name, editor) => {
			const { root } = repository();
			if (editor) git(root, "config", "core.editor", editor);
			writeFileSync(join(root, "a.txt"), "after\n");
			writeFileSync(join(root, "new.txt"), "new\n");

			const result = await commitChanges(project(root), { amend: true });

			expect(gitFailure(result)).toBeNull();
			expect(git(root, "log", "--format=%s")).toBe("base");
			expect(git(root, "show", "HEAD:a.txt")).toBe("after");
			expect(git(root, "status", "--porcelain")).toBe("");
		},
	);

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

	it("has nothing to undo on a repository's first commit", async () => {
		const { root } = repository();
		expect(await canUndoLastCommit(project(root))).toBe(false);
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "second");
		expect(await canUndoLastCommit(project(root))).toBe(true);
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

	it("never merges a diverged branch and says the branch and the remote both changed", async () => {
		const { root, origin } = repository();
		const published = publishElsewhere(origin);
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "local");
		const local = git(root, "rev-parse", "HEAD");

		const failure = await syncBranch(project(root));

		expect(failure?.message).toBe(t("scm.sync.diverged"));
		const [pull, push, ...more] = failure?.detail.split("\n") ?? [];
		expect(more).toEqual([]);
		expect(pull).toMatch(/fast-forward/i);
		expect(push).toMatch(/failed to push/);
		expect(failure?.detail).not.toMatch(/hint:/);
		expect(git(root, "rev-parse", "HEAD")).toBe(local);
		expect(git(origin, "rev-parse", "main")).toBe(published);
	});

	it("says so when the remote has commits the branch lacks after a pull that went through", async () => {
		// The pull reads `origin`; the push goes to a fork someone else pushed to.
		const { root, origin } = repository();
		const fork = join(scratch(), "fork.git");
		execFileSync("git", ["clone", "-q", "--bare", origin, fork], {
			env: environment,
		});
		publishElsewhere(fork);
		git(root, "remote", "add", "fork", fork);
		git(root, "config", "remote.pushDefault", "fork");
		git(root, "config", "push.default", "current");
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "ahead");

		const failure = await syncBranch(project(root));

		expect(failure?.message).toBe(t("scm.sync.remoteAhead"));
		expect(failure?.detail).toMatch(/failed to push/);
	});

	it("leads a push the remote refuses for its own reasons with Sync failed", async () => {
		const { root, origin } = repository();
		const hook = join(origin, "hooks", "pre-receive");
		writeFileSync(hook, "#!/bin/sh\necho 'main is protected' >&2\nexit 1\n", {
			mode: 0o755,
		});
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "ahead");

		const failure = await syncBranch(project(root));

		expect(failure?.message).toBe(t("scm.sync.failed"));
		expect(failure?.detail).toMatch(/main is protected/);
	});

	it("names a diverged branch the same way when git speaks another language", async () => {
		const { root, origin } = repository();
		publishElsewhere(origin);
		writeFileSync(join(root, "a.txt"), "after\n");
		git(root, "commit", "-qam", "local");
		const saved = { LANG: environment.LANG, LC_ALL: environment.LC_ALL };
		Object.assign(environment, { LANG: "de_DE.UTF-8", LC_ALL: "de_DE.UTF-8" });
		try {
			expect((await syncBranch(project(root)))?.message).toBe(
				t("scm.sync.diverged"),
			);
		} finally {
			Object.assign(environment, saved);
			for (const [name, value] of Object.entries(saved))
				if (value === undefined) delete environment[name];
		}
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

	it("shows new files before the first commit, staged or untracked", async () => {
		const root = scratch();
		git(root, "init", "-q", "-b", "main");
		writeFileSync(join(root, "first.txt"), "first draft\n");
		git(root, "add", "first.txt");
		writeFileSync(join(root, "other.txt"), "other draft\n");

		const repo = project(root);
		expect(await readFileDiff(repo, "first.txt")).toContain("+first draft");
		expect(await readFileDiff(repo, "other.txt")).toContain("+other draft");
	});

	it("returns Git's error instead of a --no-index diff outside a repository", async () => {
		const root = scratch();
		writeFileSync(join(root, "plain.txt"), "not a repo\n");

		const diff = await readFileDiff(project(root), "plain.txt");
		expect(diff).toMatch(/not a git repository|could not access 'HEAD'/i);
		expect(diff).not.toContain("+not a repo");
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
