import { describe, expect, it } from "vitest";
import type { Project } from "@/types";
import {
	projectForFocus,
	registeredRepositoryProject,
	repositoryProject,
} from "./repositoryProject";

describe("projectForFocus", () => {
	const focus = {
		cwd: "/work/repo/src/",
		source: "ssh" as const,
		hostId: "host-a",
		label: "pane",
	};

	it("stands the pane's folder in for the repository until its root is known", () => {
		expect(projectForFocus(focus)).toEqual({
			id: "repository:/work/repo/src/",
			name: "src",
			path: "/work/repo/src/",
			kind: "ssh",
			sshHostId: "host-a",
			isRepo: true,
		});
	});

	it("names the repository by its root once the caller has read it", () => {
		expect(projectForFocus(focus, "/work/repo")).toMatchObject({
			id: "repository:/work/repo",
			name: "repo",
			path: "/work/repo",
			sshHostId: "host-a",
		});
	});
});

describe("repositoryProject", () => {
	it("keeps a name the location carries", () => {
		expect(
			repositoryProject({ path: "/work/repo", kind: "local", name: "Shown" }),
		).toEqual({
			id: "repository:/work/repo",
			name: "Shown",
			path: "/work/repo",
			kind: "local",
			sshHostId: undefined,
			isRepo: true,
		});
	});
});

describe("registeredRepositoryProject", () => {
	const local: Project = {
		id: "proj-local",
		name: "Local",
		path: "/work/repo",
		kind: "local",
		isRepo: true,
	};
	const remote: Project = {
		id: "proj-remote",
		name: "Remote",
		path: "/work/repo",
		kind: "ssh",
		sshHostId: "host-a",
		isRepo: true,
	};
	const projects = [local, remote];

	it("finds the project registered at the repository's root on its host", () => {
		expect(
			registeredRepositoryProject(projects, {
				path: "/work/repo/",
				kind: "local",
			}),
		).toBe(local);
		expect(
			registeredRepositoryProject(projects, {
				path: "/work/repo",
				kind: "ssh",
				sshHostId: "host-a",
			}),
		).toBe(remote);
	});

	it("does not take another host's checkout at the same path", () => {
		expect(
			registeredRepositoryProject(projects, {
				path: "/work/repo",
				kind: "ssh",
				sshHostId: "host-b",
			}),
		).toBeUndefined();
		expect(
			registeredRepositoryProject([remote], {
				path: "/work/repo",
				kind: "local",
			}),
		).toBeUndefined();
		expect(
			registeredRepositoryProject(projects, {
				path: "/work/repo",
				kind: "ssh",
			}),
		).toBeUndefined();
	});

	it("has none for a linked worktree or a folder inside the checkout", () => {
		for (const path of ["/work/repo/.worktrees/fix", "/work/repo/src"]) {
			expect(
				registeredRepositoryProject(projects, { path, kind: "local" }),
			).toBeUndefined();
		}
	});
});
