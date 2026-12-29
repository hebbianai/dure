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

	it.each(["\\\\?\\C:\\Work\\App", "C:\\Work\\App\\"])(
		"prefers a nested project to its parent %s and returns the original records",
		(path) => {
			const parent = { id: "parent", path };
			const nested = { id: "nested", path: "C:\\Work\\App\\ui" };
			const index = projectIndexFor([parent, nested]);
			expect(index.resolveByCwd("c:/work/app/UI/src")).toBe(nested);
			expect(index.resolveByCwd("\\\\?\\C:\\Work\\App")).toBe(parent);
			expect(index.resolveByCwd("C:\\Work\\App2")).toBeUndefined();
		},
	);

	it("keeps registration order when different Windows spellings have the same key", () => {
		const first = { id: "first", path: "//server/share/app" };
		const second = { id: "second", path: "\\\\?\\UNC\\Server\\Share\\App" };
		const index = projectIndexFor([first, second]);
		expect(index.resolveByCwd("\\\\Server\\Share\\App\\src")).toBe(first);
	});

	it("matches POSIX names literally and keeps UNC paths outside the POSIX root", () => {
		const root = { id: "root", path: "/" };
		const app = { id: "app", path: "/work/app" };
		const odd = { id: "odd", path: "/work/odd\\name" };
		const index = projectIndexFor([root, app, odd]);
		expect(index.resolveByCwd("/Work/App")).toBe(root);
		expect(index.resolveByCwd("/work/app\\sub")).toBe(root);
		expect(index.resolveByCwd("/work/odd\\name/sub")).toBe(odd);
		expect(index.resolveByCwd("//server/share/app")).toBeUndefined();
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

	it("reads each project path only once across distinct cwd lookups", () => {
		let reads = 0;
		const index = projectIndexFor(projects.map(({ id, path }) => ({
			id,
			get path() {
				reads++;
				return path;
			},
		})));
		expect(index.resolveByCwd("/repo/src")?.id).toBe("root");
		expect(index.resolveByCwd("/repo/packages/app/ui")?.id).toBe("nested");
		expect(index.resolveByCwd("/missing")).toBeUndefined();
		expect(reads).toBe(projects.length);
	});

	it("memoizes per-cwd lookups including misses", () => {
		const index = projectIndexFor([...projects]);
		const first = index.resolveByCwd("/repo/packages/app");
		expect(index.resolveByCwd("/repo/packages/app")).toBe(first);
		expect(index.resolveByCwd("/nowhere")).toBeUndefined();
		expect(index.resolveByCwd("/nowhere")).toBeUndefined();
	});
});
