import { describe, expect, it } from "vitest";
import { repositoryNameHint } from "@/lib/spaces/repositoryNameHint";

const hosts = [
	{ id: "h1", name: "build-server" },
	{ id: "h2", name: "gpu-server" },
];
const atlas = (
	id: string,
	facts: { path?: string; sshHostId?: string; repositoryKey?: string },
) => ({ id, name: "atlas", path: "/srv/atlas", ...facts });
const hints = (projects: ReturnType<typeof atlas>[]) =>
	projects.map(({ id }) => repositoryNameHint(id, projects, hosts));

describe("repositoryNameHint", () => {
	it("adds nothing to a name of its own, however many copies have it", () => {
		const repositoryKey = "git.example.com/acme/atlas";
		expect(
			hints([
				atlas("here", { repositoryKey }),
				atlas("there", { repositoryKey, sshHostId: "h1" }),
				{ ...atlas("web", {}), name: "website" },
			]),
		).toEqual([undefined, undefined, undefined]);
		expect(repositoryNameHint(undefined, [], hosts)).toBeUndefined();
	});

	it("tells repositories of one name apart by owner, server or folder", () => {
		expect(
			hints([
				atlas("acme", { repositoryKey: "git.example.com/acme/atlas" }),
				atlas("nested", { repositoryKey: "git.example.com/group/sub/atlas" }),
				atlas("bare", { repositoryKey: "git.example.com/atlas" }),
				atlas("server", { sshHostId: "h1" }),
				atlas("folder", { path: "/Users/dev/forks/atlas" }),
			]),
		).toEqual([
			"acme",
			"group/sub",
			"git.example.com",
			"build-server",
			"forks/atlas",
		]);
	});

	it("gives every copy the hint of the repository it is listed under", () => {
		const repositoryKey = "git.example.com/acme/atlas";
		expect(
			hints([
				atlas("here", { repositoryKey }),
				atlas("there", { repositoryKey, sshHostId: "h1" }),
				atlas("other", { sshHostId: "h2" }),
			]),
		).toEqual(["acme", "acme", "gpu-server"]);
	});

	it("says in full what would still read alike", () => {
		expect(
			hints([
				atlas("one", { repositoryKey: "git.example.com/acme/atlas" }),
				atlas("two", { repositoryKey: "code.example.org/acme/atlas" }),
				atlas("three", { sshHostId: "h1" }),
				atlas("four", { sshHostId: "h1", path: "/opt/atlas" }),
				atlas("five", { path: "/a/work/atlas" }),
				atlas("six", { path: "/b/work/atlas" }),
			]),
		).toEqual([
			"git.example.com/acme/atlas",
			"code.example.org/acme/atlas",
			"build-server · /srv/atlas",
			"build-server · /opt/atlas",
			"/a/work/atlas",
			"/b/work/atlas",
		]);
	});
});
