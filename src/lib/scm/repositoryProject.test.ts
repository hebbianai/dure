import { describe, expect, it } from "vitest";
import { projectForFocus, repositoryProject } from "./repositoryProject";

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
