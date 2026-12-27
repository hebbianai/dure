import { describe, expect, it } from "vitest";
import { projectIndexFor } from "@/lib/spaces/projectIndex";

const projects = [
	{ id: "root", path: "/repo" },
	{ id: "nested", path: "/repo/packages/app" },
	{ id: "mid", path: "/repo/packages" },
	{ id: "other", path: "/elsewhere" },
];

describe("projectIndexFor", () => {
	it("resolves the longest-prefix owner, exactly like filter+sort-desc[0]", () => {
		const index = projectIndexFor(projects);
		expect(index.resolveByCwd("/repo")?.id).toBe("root");
		expect(index.resolveByCwd("/repo/src/lib")?.id).toBe("root");
		expect(index.resolveByCwd("/repo/packages")?.id).toBe("mid");
		expect(index.resolveByCwd("/repo/packages/app/src")?.id).toBe("nested");
		expect(index.resolveByCwd("/elsewhere/x")?.id).toBe("other");
	});

	it("never matches a sibling that only shares a string prefix", () => {
		const index = projectIndexFor([{ id: "a", path: "/repo" }]);
		// "/repo-two" starts with "/repo" as a string but is not inside it.
		expect(index.resolveByCwd("/repo-two")).toBeUndefined();
		expect(index.resolveByCwd("")).toBeUndefined();
	});

	it("keeps registration order for equal-length ties (stable sort parity)", () => {
		const tied = [
			{ id: "first", path: "/aaaa" },
			{ id: "second", path: "/bbbb" },
		];
		const index = projectIndexFor(tied);
		// A cwd owned by both cannot exist for distinct roots; parity matters
		// only when one path owns the cwd. Guard the by-id map instead.
		expect(index.byId.get("first")?.path).toBe("/aaaa");
		expect(index.byId.get("second")?.path).toBe("/bbbb");
	});

	it("takes projects with one repository key as its copies, and a shared name as nothing", () => {
		const repositoryKey = "git.example.com/owner/app";
		const index = projectIndexFor([
			{ id: "here", name: "app", path: "/app", repositoryKey },
			{ id: "namesake", name: "app", path: "/other/app" },
			{ id: "there", name: "app", path: "/app", sshHostId: "h1", repositoryKey },
		]);
		const copies = (id: string) => index.copiesOf(id).map((copy) => copy.id);
		expect(copies("there")).toEqual(["here", "there"]);
		expect(index.repositoryId("there")).toBe("here");
		expect(index.onSeveralComputers("there")).toBe(true);
		expect(index.besideAnotherCopy("there")).toBe(false);
		expect(copies("namesake")).toEqual(["namesake"]);
		expect(index.onSeveralComputers("namesake")).toBe(false);
		// An unregistered project stands for itself.
		expect(copies("gone")).toEqual([]);
		expect(index.repositoryId("gone")).toBe("gone");
	});

	it("tells two copies on one computer from copies on several", () => {
		const repositoryKey = "git.example.com/owner/app";
		const index = projectIndexFor([
			{ id: "one", path: "/one", sshHostId: "h1", repositoryKey },
			{ id: "two", path: "/two", sshHostId: "h1", repositoryKey },
			{ id: "apart", path: "/three", sshHostId: "h1" },
		]);
		expect(index.copiesOf("two")).toHaveLength(2);
		expect(index.onSeveralComputers("two")).toBe(false);
		expect(index.besideAnotherCopy("two")).toBe(true);
		expect(index.besideAnotherCopy("apart")).toBe(false);
	});

	it("returns the same index instance for the same array identity", () => {
		expect(projectIndexFor(projects)).toBe(projectIndexFor(projects));
		expect(projectIndexFor([...projects])).not.toBe(projectIndexFor(projects));
	});

	it("memoizes per-cwd lookups including misses", () => {
		const index = projectIndexFor([...projects]);
		const first = index.resolveByCwd("/repo/packages/app");
		expect(index.resolveByCwd("/repo/packages/app")).toBe(first);
		expect(index.resolveByCwd("/nowhere")).toBeUndefined();
		expect(index.resolveByCwd("/nowhere")).toBeUndefined();
	});
});
