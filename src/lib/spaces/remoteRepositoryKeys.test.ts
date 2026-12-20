import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const remoteProjectDirectory = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	remoteProjectDirectory,
}));

import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	installRemoteRepositoryKeys,
	serverGitAnswered,
} from "@/lib/spaces/remoteRepositoryKeys";
import { useStore } from "@/store";
import type { Project, SshHostConfig } from "@/types";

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
/** These servers' backends reported their release. */
const reported = new Set<string>();
const reports = (hostId: string) => {
	reported.add(hostId);
	const ids = [...reported];
	useBackendCompatibilityStore.setState({
		profiles: ids.map((id) => ({
			id: `box-${id}`,
			target: { source: "ssh", remote: host(id), appHostId: id },
		})) as never,
		backends: ids.map((id) => ({
			profileId: `box-${id}`,
			remote: null,
			kind: "current",
			version: "1.0.0",
		})) as never,
	});
};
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
		useStore.setState({ projects, sshHosts: [host("one"), host("two")] });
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
		useStore.setState({ projects: [], sshHosts: [] });
		useBackendCompatibilityStore.setState({ backends: [], profiles: [] });
		reported.clear();
	});

	it("reads a server only after its backend reported, and keeps only the key", async () => {
		start([project("a", "one"), project("b", "two")]);
		await settle();
		expect(readPaths()).toEqual([]);
		reports("one");
		await settle();
		expect(keys()).toEqual({ a: "git.example.com/o/app", b: undefined });
		expect(JSON.stringify(useStore.getState().projects)).not.toContain(
			"secret",
		);
	});

	it("reads a server with no backend once git answered there, as a view opened", async () => {
		start([project("a", "one"), project("b", "two")]);
		await settle();
		expect(readPaths()).toEqual([]);
		serverGitAnswered("one");
		serverGitAnswered("one");
		await settle();
		expect(readPaths()).toEqual(["/srv/a"]);
		expect(keys()).toEqual({ a: "git.example.com/o/app", b: undefined });
	});

	it("hears no answer once it stopped", async () => {
		start([project("a", "one")]);
		stop();
		serverGitAnswered("one");
		await settle();
		expect(readPaths()).toEqual([]);
	});

	it("takes a backend's report as its server's answer, not its silence", async () => {
		start([project("a", "one")]);
		const target = { source: "ssh", remote: host("one"), appHostId: "one" };
		const status = (backend: object) => ({
			profiles: [{ id: "box", target }] as never,
			backends: [{ profileId: "box", remote: null, ...backend }] as never,
		});
		for (const silent of [
			{ kind: "unreachable" },
			// Known from its profile alone, with no answer from it.
			{ kind: "outdated", reason: "features", version: null },
		]) {
			useBackendCompatibilityStore.setState(status(silent));
			await settle();
			expect(readPaths()).toEqual([]);
		}
		useBackendCompatibilityStore.setState(
			status({ kind: "current", version: "1.0.0" }),
		);
		await settle();
		expect(readPaths()).toEqual(["/srv/a"]);
	});

	it("follows an origin that moved or went, and leaves what it could not read", async () => {
		const keyed = (id: string) => ({
			...project(id, "one"),
			repositoryKey: "git.example.com/o/before",
		});
		remoteProjectDirectory.mockImplementation(async (_host, path: string) => {
			if (path === "/srv/silent") throw new Error("timed out");
			return {
				path,
				isRepo: path !== "/srv/folder",
				origin: path === "/srv/moved" ? "git@git.example.com:o/app.git" : null,
			};
		});
		start(["moved", "removed", "folder", "silent"].map(keyed));
		reports("one");
		await settle();
		expect(keys()).toEqual({
			moved: "git.example.com/o/app",
			removed: undefined,
			folder: "git.example.com/o/before",
			silent: "git.example.com/o/before",
		});
	});

	it("reads only server repositories, each once, past one that fails", async () => {
		remoteProjectDirectory
			.mockRejectedValueOnce(new Error("no such folder"))
			.mockResolvedValueOnce({ path: "", isRepo: true, origin: null });
		start([
			project("local"),
			{ ...project("folder", "one"), isRepo: false },
			project("gone", "one"),
			project("no-origin", "one"),
			project("old", "one"),
		]);
		reports("one");
		await settle();
		reports("one");
		await settle();
		expect(readPaths()).toEqual(["/srv/gone", "/srv/no-origin", "/srv/old"]);
		expect(keys()).toEqual({
			local: undefined,
			folder: undefined,
			gone: undefined,
			"no-origin": undefined,
			old: "git.example.com/o/app",
		});
	});
});
