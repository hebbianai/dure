import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const remoteProjectDirectory = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	remoteProjectDirectory,
}));

import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { installRemoteRepositoryKeys } from "@/lib/spaces/remoteRepositoryKeys";
import { useStore } from "@/store";
import type { Agent, GitStatus, Project, SshHostConfig } from "@/types";

const host = (id: string): SshHostConfig => ({
	id,
	name: id,
	host: `${id}.example.com`,
	port: 22,
	user: "dev",
	auth: "auto",
});
const project = (id: string, sshHostId?: string): Project => ({
	id,
	name: "app",
	path: `/srv/${id}`,
	kind: sshHostId ? "ssh" : "local",
	...(sshHostId ? { sshHostId } : {}),
	isRepo: true,
});
const agentOf = (projectId: string) =>
	({ id: `agent-${projectId}`, projectId }) as Agent;
const answers = (projectId: string) =>
	useStore
		.getState()
		.setGitStatus(`agent-${projectId}`, { isRepo: true } as GitStatus);
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const readPaths = () =>
	remoteProjectDirectory.mock.calls.map(([, path]) => path);
const keys = () =>
	Object.fromEntries(
		useStore.getState().projects.map((it) => [it.id, it.repositoryKey]),
	);

describe("installRemoteRepositoryKeys", () => {
	let stop = () => {};
	function start(projects: Project[]) {
		useStore.setState({
			projects,
			sshHosts: [host("one"), host("two")],
			agents: projects.map(({ id }) => agentOf(id)),
		});
		stop = installRemoteRepositoryKeys();
	}
	beforeEach(() => {
		remoteProjectDirectory.mockReset().mockResolvedValue({
			path: "/srv/a",
			isRepo: true,
			origin: "https://user:secret@git.example.com/o/app.git",
		});
	});
	afterEach(() => {
		stop();
		useStore.setState({
			projects: [],
			sshHosts: [],
			agents: [],
			gitStatuses: {},
			gitStatusErrors: {},
		});
		useBackendCompatibilityStore.setState({ backends: [], profiles: [] });
	});

	it("reads a server only after its git status came back, and keeps only the key", async () => {
		start([project("a", "one"), project("b", "two")]);
		useStore.getState().setGitStatusError("agent-b", "timed out");
		await settle();
		expect(readPaths()).toEqual([]);
		answers("a");
		await settle();
		expect(keys()).toEqual({ a: "git.example.com/o/app", b: undefined });
		expect(JSON.stringify(useStore.getState().projects)).not.toContain(
			"secret",
		);
	});

	it("takes a backend's report as its server's answer, not its silence", async () => {
		start([project("a", "one")]);
		const target = { source: "ssh", remote: host("one"), appHostId: "one" };
		const status = (kind: "unreachable" | "gone") => ({
			profiles: [{ id: "box", target }] as never,
			backends: [{ profileId: "box", remote: null, kind }] as never,
		});
		useBackendCompatibilityStore.setState(status("unreachable"));
		await settle();
		expect(readPaths()).toEqual([]);
		useBackendCompatibilityStore.setState(status("gone"));
		await settle();
		expect(readPaths()).toEqual(["/srv/a"]);
	});

	it("reads only server repositories without a key, each once, past one that fails", async () => {
		remoteProjectDirectory
			.mockRejectedValueOnce(new Error("no such folder"))
			.mockResolvedValueOnce({ path: "", isRepo: true, origin: null });
		start([
			project("local"),
			{ ...project("keyed", "one"), repositoryKey: "git.example.com/o/k" },
			{ ...project("folder", "one"), isRepo: false },
			project("gone", "one"),
			project("no-origin", "one"),
			project("old", "one"),
		]);
		answers("old");
		await settle();
		answers("gone");
		await settle();
		expect(readPaths()).toEqual(["/srv/gone", "/srv/no-origin", "/srv/old"]);
		expect(keys()).toEqual({
			local: undefined,
			keyed: "git.example.com/o/k",
			folder: undefined,
			gone: undefined,
			"no-origin": undefined,
			old: "git.example.com/o/app",
		});
	});
});
