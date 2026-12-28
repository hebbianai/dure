import { execFileSync, spawnSync } from "node:child_process";
import {
	mkdtempSync,
	readFileSync,
	rmSync,
	statSync,
	utimesSync,
	writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { withoutLocalGitOverrides } from "../../../../scripts/lib/git-environment.mjs";
import { allowProcessTestTime } from "@/test/processTests";
import type { Project } from "@/types";
import { readFileDiff } from "../desktopGit";
import {
	type GitInfo,
	GitHostDisconnected,
	GitHostUnreachable,
	gitExec,
	gitInfo,
} from "./git";

const ipc = vi.hoisted(() => ({ local: vi.fn(), ssh: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
	gitExecLocal: ipc.local,
	sshExecOnce: ipc.ssh,
	hostToOpts: (host: unknown) => host,
}));
vi.mock("@/store", () => ({
	useStore: { getState: () => ({ sshHosts: [{ id: "host-a", name: "Build box" }] }) },
}));

// The status and exec tests run real git.
allowProcessTestTime();

const roots: string[] = [];
const environment = { ...withoutLocalGitOverrides(), GIT_OPTIONAL_LOCKS: "1" };
afterEach(() => {
	for (const root of roots.splice(0))
		rmSync(root, { recursive: true, force: true });
	vi.clearAllMocks();
});

function fixture(): string {
	const root = mkdtempSync(join(tmpdir(), "dure-status-read-"));
	roots.push(root);
	const git = (...args: string[]) =>
		execFileSync("git", ["-C", root, ...args], {
			env: environment,
			stdio: "pipe",
		});
	git("init", "-q", "-b", "main");
	git("config", "user.name", "Status fixture");
	git("config", "user.email", "status@example.invalid");
	git("config", "commit.gpgSign", "false");
	git("config", "core.hooksPath", join(root, "no-hooks"));
	for (const name of ["clean.txt", "dirty.txt", "staged.txt"])
		writeFileSync(join(root, name), "before\n");
	git("add", ".");
	git("commit", "-qm", "fixture");
	writeFileSync(join(root, "dirty.txt"), "after\n");
	writeFileSync(join(root, "staged.txt"), "after\n");
	git("add", "staged.txt");
	writeFileSync(join(root, "new.txt"), "new\n");
	// Content is unchanged but its cached index stat is stale, as after an
	// editor saves identical text. A normal status read writes a new index.
	utimesSync(join(root, "clean.txt"), new Date(60_000), new Date(60_000));
	return root;
}

function result(command: string, args: string[]) {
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

/** A project for `root` whose git runs for real, locally or as the exact
 *  remote shell command the product builds. No SSH host is contacted. */
function realGitProject(root: string, kind: Project["kind"]): Project {
	ipc.local.mockImplementation(async (path: string, args: string[]) =>
		result("git", ["-C", path, ...args]),
	);
	ipc.ssh.mockImplementation(async (_host: unknown, command: string) =>
		result("sh", ["-c", command]),
	);
	return {
		id: "fixture",
		name: "fixture",
		path: root,
		kind,
		sshHostId: "host-a",
	} as Project;
}

async function readStatus(project: Project): Promise<GitInfo> {
	const read = await gitInfo(project);
	if ("unreadable" in read) throw new Error(read.unreadable.stderr);
	return read;
}

it.each(["local", "ssh"] as const)(
	"%s status reports current changes without rewriting the index",
	async (kind) => {
		const root = fixture();
		const project = realGitProject(root, kind);
		const index = join(root, ".git", "index");
		const before = readFileSync(index);
		const modified = statSync(index).mtimeMs;
		for (let read = 0; read < 3; read++) {
			const info = await readStatus(project);
			expect(info.branch).toBe("main");
			expect(info.files).toEqual(
				expect.arrayContaining([
					{ xy: ".M", path: "dirty.txt" },
					{ xy: "M.", path: "staged.txt" },
					{ xy: "??", path: "new.txt" },
				]),
			);
			expect(info.files).toHaveLength(3);
			expect(readFileSync(index)).toEqual(before);
			expect(statSync(index).mtimeMs).toBe(modified);
		}
		// Explicit user writes still go through the normal mutation path.
		expect((await gitExec(project, ["add", "dirty.txt"])).code).toBe(0);
		expect((await readStatus(project)).files).toContainEqual({
			xy: "M.",
			path: "dirty.txt",
		});
	},
);

it.each(["local", "ssh"] as const)(
	"%s status passes the exact renamed Unicode path to the file diff",
	async (kind) => {
		const root = fixture();
		const project = realGitProject(root, kind);
		const name = "작업 기록.txt";
		expect((await gitExec(project, ["config", "core.quotePath", "true"])).code).toBe(0);
		expect((await gitExec(project, ["config", "status.renames", "true"])).code).toBe(0);
		expect((await gitExec(project, ["mv", "clean.txt", name])).code).toBe(0);
		writeFileSync(join(root, name), "renamed and edited\n");

		const info = await readStatus(project);
		const renamed = info.files.find((file) => file.xy === "RM")!;
		expect(await readFileDiff(project, renamed.path)).toContain("+renamed and edited");
		expect(renamed.path).toBe(name);
		expect(info.files).toHaveLength(4);
	},
);

it.each(["local", "ssh"] as const)(
	"%s status of a checkout that is gone says git could not read it",
	async (kind) => {
		const root = fixture();
		rmSync(root, { recursive: true, force: true });

		const read = await gitInfo(realGitProject(root, kind));

		expect(read).not.toHaveProperty("branch");
		const { unreadable } = read as Extract<typeof read, { unreadable: unknown }>;
		expect(unreadable.code).not.toBe(0);
		expect(unreadable.stderr).toContain(root);
	},
);

it("rejects with the Host and the backend's reason when the connection fails before git runs", async () => {
	const reason = "connect build.example.test:22: Connection refused (os error 61)";
	ipc.ssh.mockRejectedValue(reason);
	const project = { id: "p", name: "p", path: "/srv/repo", kind: "ssh", sshHostId: "host-a" } as Project;

	const request = gitExec(project, ["status"]);

	await expect(request).rejects.toBeInstanceOf(GitHostUnreachable);
	await expect(request).rejects.toMatchObject({ host: "Build box", reason });
});

it("keeps the backend's own failure for a request that reached the Host but didn't come back whole", async () => {
	ipc.ssh.mockRejectedValue("ssh_exec_timeout");
	const project = { id: "p", name: "p", path: "/srv/repo", kind: "ssh", sshHostId: "host-a" } as Project;

	const request = gitExec(project, ["push"]);

	await expect(request).rejects.toBe("ssh_exec_timeout");
});

it("rejects with GitHostDisconnected when the connection drops after git has started", async () => {
	ipc.ssh.mockRejectedValue("ssh_exec_connection_lost: Transport read: unexpected eof");
	const project = { id: "p", name: "p", path: "/srv/repo", kind: "ssh", sshHostId: "host-a" } as Project;

	const request = gitExec(project, ["pull"]);

	await expect(request).rejects.toBeInstanceOf(GitHostDisconnected);
	await expect(request).rejects.toMatchObject({
		host: "Build box",
		reason: "Transport read: unexpected eof",
	});
});
