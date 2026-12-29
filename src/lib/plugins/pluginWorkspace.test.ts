import { describe, expect, it } from "vitest";
import { fnv1a32Hex } from "@/lib/platform/hash";
import { pluginWorkspaceContext } from "@/lib/plugins/pluginWorkspace";
import type { Project } from "@/types";

const projects: Project[] = [
	{
		id: "repo",
		name: "Repo",
		path: "/work/repo",
		kind: "local",
		isRepo: true,
	},
	{
		id: "nested",
		name: "Nested",
		path: "/work/repo/packages/app",
		kind: "local",
		isRepo: true,
	},
];

describe("pluginWorkspaceContext", () => {
	it("uses the longest owning project root instead of a terminal subdirectory", () => {
		expect(
			pluginWorkspaceContext(
				{ cwd: "/work/repo/packages/app/src/", source: "local" },
				projects,
			),
		).toEqual({
			root: "/work/repo/packages/app",
			projectId: "nested",
			scopeKey: "local:local:nested",
			watchKey: "local:local:nested",
			source: "local",
		});
	});

	it("returns the nearest registered Windows root in its original spelling", () => {
		const result = pluginWorkspaceContext(
			{ cwd: "c:/work/app/UI/src", source: "local" },
			[
				{ ...projects[0], path: "\\\\?\\C:\\Work\\App" },
				{ ...projects[1], path: "C:\\Work\\App\\ui\\" },
			],
		);
		expect(result).toMatchObject({
			root: "C:\\Work\\App\\ui",
			projectId: "nested",
			watchKey: "local:local:nested",
		});
	});

	it("shares a watch key across unregistered Windows spellings without rewriting the root", () => {
		const context = (cwd: string) => pluginWorkspaceContext({ cwd, source: "local" }, []);
		const verbatim = context("\\\\?\\UNC\\Server\\Share\\App\\");
		expect(verbatim?.root).toBe("\\\\?\\UNC\\Server\\Share\\App");
		expect(verbatim?.watchKey).toBe(context("//server/share/app")?.watchKey);
		expect(context("C:\\")?.root).toBe("C:\\");
		expect(context("/Work/Odd\\Name/")?.watchKey).toBe(
			`local:local:unregistered:${fnv1a32Hex("/Work/Odd\\Name")}`,
		);
	});

	it("does not match an SSH project from a different host", () => {
		const result = pluginWorkspaceContext(
			{ cwd: "/srv/repo", source: "ssh", hostId: "host-b" },
			[
				{
					id: "remote",
					name: "Remote",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-a",
					isRepo: true,
				},
			],
		);
		expect(result?.scopeKey).toBeNull();
		expect(result?.watchKey).toMatch(/^ssh:host-b:unregistered:/);
	});
});
