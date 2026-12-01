import { describe, expect, it } from "vitest";
import { classifyTerminalPaneHost } from "@/lib/terminal/paneHostIdentity";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import type { Project } from "@/types";
import {
	gitPaneKey,
	gitPaneLocation,
	gitPaneParams,
	locateSavedGitPanes,
} from "./gitPaneTarget";

describe("gitPaneParams", () => {
	it("names a local checkout by its root, without a trailing slash", () => {
		expect(gitPaneParams({ path: "/repo/.worktrees/fix/", kind: "local" })).toEqual({
			path: "/repo/.worktrees/fix",
			source: "local",
		});
		expect(gitPaneParams({ path: "/", kind: "local" })).toEqual({
			path: "/",
			source: "local",
		});
	});

	it("names an SSH checkout's host, which then owns the pane", () => {
		const params = gitPaneParams({
			path: "/srv/app",
			kind: "ssh",
			sshHostId: "host-a",
		});
		expect(params).toEqual({ path: "/srv/app", source: "ssh", hostId: "host-a" });
		expect(classifyTerminalPaneHost(params, "host-a")).toBe("owned");
		expect(classifyTerminalPaneHost(params, "host-b")).toBe("other");
	});

	it("leaves a local checkout to no host", () => {
		const params = gitPaneParams({
			path: "/repo",
			kind: "local",
			sshHostId: "stale-host",
		});
		expect(params).toEqual({ path: "/repo", source: "local" });
		expect(classifyTerminalPaneHost(params, "stale-host")).toBe("other");
	});
});

describe("gitPaneLocation", () => {
	it.each([
		[{ path: "/repo", source: "local" }, { path: "/repo", kind: "local" }],
		[
			{ path: "/srv/app", source: "ssh", hostId: "host-a" },
			{ path: "/srv/app", kind: "ssh", sshHostId: "host-a" },
		],
	])("reads the checkout %j names", (params, location) => {
		expect(gitPaneLocation({ component: "git", params })).toEqual(location);
	});

	it.each([
		{},
		{ projectId: "project-1" },
		{ path: "", source: "local" },
		{ path: 12, source: "local" },
		{ path: "/repo" },
		{ path: "/repo", source: "remote" },
		{ path: "/srv/app", source: "ssh" },
		{ path: "/srv/app", source: "ssh", hostId: "" },
	])("finds no checkout in %j", (params) => {
		expect(gitPaneLocation({ component: "git", params })).toBeUndefined();
	});

	it.each([undefined, "fileviewer", "terminal", "future-content"])(
		"does not read %s content as Git",
		(component) => {
			const params = { path: "/repo", source: "local" };
			expect(gitPaneLocation({ component, params })).toBeUndefined();
		},
	);
});

describe("gitPaneKey", () => {
	it("is one key per root and host", () => {
		const root = gitPaneKey({ path: "/repo", kind: "local", name: "Dure" });
		expect(gitPaneKey({ path: "/repo/", kind: "local" })).toBe(root);
		expect(gitPaneKey({ path: "/repo/.worktrees/fix", kind: "local" })).not.toBe(
			root,
		);
		expect(
			gitPaneKey({ path: "/repo", kind: "ssh", sshHostId: "host-a" }),
		).not.toBe(root);
		expect(
			gitPaneKey({ path: "/repo", kind: "ssh", sshHostId: "host-a" }),
		).not.toBe(gitPaneKey({ path: "/repo", kind: "ssh", sshHostId: "host-b" }));
	});
});

describe("locateSavedGitPanes", () => {
	const local: Project = {
		id: "project-local",
		name: "Dure",
		path: "/repo/",
		kind: "local",
		isRepo: true,
	};
	const remote: Project = {
		id: "project-remote",
		name: "App",
		path: "/srv/app",
		kind: "ssh",
		sshHostId: "host-a",
		isRepo: true,
	};
	const layout = (panels: Record<string, unknown>) => ({
		grid: { root: { type: "branch", data: [] } },
		panels,
	});

	it("gives a pane saved under a project ID that project's location", () => {
		const saved = {
			"space-1": layout({
				"git:project-local": {
					id: "git:project-local",
					contentComponent: "git",
					title: "Git · Dure",
					params: { projectId: local.id },
				},
				"pane-2": {
					id: "pane-2",
					contentComponent: "git",
					params: { projectId: remote.id },
				},
			}),
		};

		const located = locateSavedGitPanes(saved, [local, remote]);

		expect(panelsFromLayout(located["space-1"])).toEqual([
			{
				id: "git:project-local",
				component: "git",
				params: { path: "/repo", source: "local" },
			},
			{
				id: "pane-2",
				component: "git",
				params: { path: "/srv/app", source: "ssh", hostId: "host-a" },
			},
		]);
		expect(
			(located["space-1"] as { panels: Record<string, { title?: string }> })
				.panels["git:project-local"].title,
		).toBe("Git · Dure");
	});

	it("returns saved layouts as they were when nothing names a project", () => {
		const saved = {
			"space-1": layout({
				current: {
					id: "current",
					contentComponent: "git",
					params: { path: "/repo", source: "local" },
				},
				terminal: {
					id: "terminal",
					contentComponent: "terminal",
					params: { projectId: local.id },
				},
			}),
		};
		expect(locateSavedGitPanes(saved, [local])).toBe(saved);
	});

	it("keeps a pane whose project is gone as it was saved", () => {
		const panel = {
			id: "git:gone",
			contentComponent: "git",
			params: { projectId: "gone" },
		};
		const saved = { "space-1": layout({ "git:gone": panel }) };
		const located = locateSavedGitPanes(saved, [local]);
		expect(located).toBe(saved);
		expect(gitPaneLocation(panelsFromLayout(located["space-1"])[0])).toBeUndefined();
	});
});
