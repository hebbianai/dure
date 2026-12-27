import { describe, expect, it } from "vitest";
import {
	groupSpacesByRepository,
	repositoryRemoteHostId,
	spaceRepositoryGroupKey,
} from "@/lib/spaces/spaceRepositoryGroups";

interface Row {
	readonly key: string;
	readonly projectId?: string;
	readonly projectName: string;
	readonly hostId?: string;
}

describe("groupSpacesByRepository", () => {
	it("groups by project identity while preserving first-group and pane order", () => {
		const rows: Row[] = [
			{ key: "alpha-1", projectId: "alpha", projectName: "Alpha" },
			{ key: "beta-1", projectId: "beta", projectName: "Beta" },
			{ key: "alpha-2", projectId: "alpha", projectName: "Alpha" },
		];

		expect(groupSpacesByRepository(rows)).toEqual([
			{
				key: '["project","alpha"]',
				label: "Alpha",
				projectId: "alpha",
				spaces: [rows[0], rows[2]],
			},
			{
				key: '["project","beta"]',
				label: "Beta",
				projectId: "beta",
				spaces: [rows[1]],
			},
		]);
	});

	it("does not merge repositories that happen to share a display name", () => {
		const groups = groupSpacesByRepository([
			{ key: "local", projectId: "local-app", projectName: "app" },
			{ key: "remote", projectId: "remote-app", projectName: "app" },
		] satisfies Row[]);

		expect(groups).toHaveLength(2);
		expect(groups.map((group) => group.spaces[0]?.key)).toEqual([
			"local",
			"remote",
		]);
	});

	it("uses host and location label as the safe fallback for unregistered panes", () => {
		const groups = groupSpacesByRepository([
			{ key: "local-1", projectName: "로컬" },
			{ key: "remote-1", projectName: "work", hostId: "host-a" },
			{ key: "local-2", projectName: "로컬" },
			{ key: "remote-2", projectName: "work", hostId: "host-b" },
		] satisfies Row[]);

		expect(groups.map((group) => group.spaces.map((row) => row.key))).toEqual([
			["local-1", "local-2"],
			["remote-1"],
			["remote-2"],
		]);
	});
});
describe("repositoryRemoteHostId", () => {
	const remoteProject = { id: "remote-app", path: "/repo", sshHostId: "host-a" };
	const localProject = { id: "local-app", path: "/repo" };

	it("keeps a remote repository remote while only local panes are open", () => {
		// hostId는 ssh pane과 원격 세션 에이전트만 채운다 — 원격 저장소에 평범한
		// 로컬 터미널만 떠 있는 순간에도 저장소 정체성은 바뀌지 않아야 한다.
		const [group] = groupSpacesByRepository([
			{ key: "term", projectId: "remote-app", projectName: "work" },
		] satisfies Row[]);

		expect(repositoryRemoteHostId(group, [remoteProject])).toBe("host-a");
	});

	it("reads a local repository as local even when a pane carries a host", () => {
		// 기록이 로컬이면 pane이 무엇을 달고 있든 로컬이다 — 폴백은 등록된
		// 기록이 아예 없는 그룹 전용이다.
		const [group] = groupSpacesByRepository([
			{ key: "ssh", projectId: "local-app", projectName: "app", hostId: "host-z" },
		] satisfies Row[]);

		expect(repositoryRemoteHostId(group, [localProject])).toBeUndefined();
	});

	it("treats an empty sshHostId as no host rather than a remote identity", () => {
		const [group] = groupSpacesByRepository([
			{ key: "term", projectId: "blank-app", projectName: "app" },
		] satisfies Row[]);

		expect(
			repositoryRemoteHostId(group, [{ id: "blank-app", path: "/repo", sshHostId: "" }]),
		).toBeUndefined();
	});

	it("falls back to the pane host for groups with no registered project", () => {
		const [group] = groupSpacesByRepository([
			{ key: "ssh", projectName: "work", hostId: "host-b" },
		] satisfies Row[]);

		expect(repositoryRemoteHostId(group, [])).toBe("host-b");
	});
});

describe("spaceRepositoryGroupKey", () => {
	it("matches the key groupSpacesByRepository assigns", () => {
		const row: Row = { key: "k", projectName: "work", hostId: "host-a" };
		expect(spaceRepositoryGroupKey(row)).toBe(groupSpacesByRepository([row])[0].key);
	});
});

describe("group project identity", () => {
	it("carries the registered project on a project-keyed group and nothing on a location group", () => {
		const [project, location] = groupSpacesByRepository([
			{ key: "a", projectId: "alpha", projectName: "Alpha" },
			{ key: "b", projectName: "로컬" },
		]);
		expect(project.projectId).toBe("alpha");
		expect(location.projectId).toBeUndefined();
	});

});
