import { describe, expect, it } from "vitest";
import {
	groupSpacesByRepository,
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
				spaces: [rows[0], rows[2]],
			},
			{
				key: '["project","beta"]',
				label: "Beta",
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

describe("spaceRepositoryGroupKey", () => {
	it("matches the key groupSpacesByRepository assigns", () => {
		const row: Row = { key: "k", projectName: "work", hostId: "host-a" };
		expect(spaceRepositoryGroupKey(row)).toBe(groupSpacesByRepository([row])[0].key);
	});
});
