import { describe, expect, it } from "vitest";
import { storageRows } from "@/lib/scm/worktrees/storageRows";
import type {
	CheckoutStorage,
	WorktreeReclaimCandidate,
	WorktreeReclaimScan,
} from "@/lib/scm/worktrees/worktreeReclaim";

const GIB = 1024 ** 3;
const REPO = "/work/app";

function candidate(
	path: string,
	hold: WorktreeReclaimCandidate["hold"],
	sizeBytes: number | null,
): WorktreeReclaimCandidate {
	const name = path.split("/").pop() as string;
	return {
		instance: {
			schemaVersion: 1,
			canonicalPath: path,
			gitCommonDir: `${REPO}/.git`,
			gitDir: `${REPO}/.git/worktrees/${name}`,
			instanceToken: `dwt1_${"a".repeat(31)}${name.length % 10}`,
		},
		branch: `agent/${name}`,
		hold,
		sizeBytes,
	};
}

const merged = candidate(`${REPO}/.worktrees/merged`, null, 32 * GIB);
const idle = candidate(`${REPO}/.worktrees/idle`, null, 2 * GIB);
const running = candidate(`${REPO}/.worktrees/running`, "in_use", null);
const elsewhere = candidate("/data/runs/app-side", "dirty", null);
const scan: WorktreeReclaimScan = {
	repositoryPath: REPO,
	checkouts: [running, idle, elsewhere, merged],
};

function entry(
	path: string,
	buildGib: number,
	extra: Partial<CheckoutStorage["checkouts"][number]> = {},
) {
	return {
		path,
		branch: null,
		main: false,
		buildOutputBytes: buildGib * GIB,
		reclaim: null,
		reclaimReason: null,
		...extra,
	};
}

const storage: CheckoutStorage = {
	repositoryPath: REPO,
	volume: { id: "1", freeBytes: 40 * GIB, totalBytes: 400 * GIB },
	checkouts: [
		entry(REPO, 8, { branch: "main", main: true }),
		entry(merged.instance.canonicalPath, 31, {
			reclaim: merged,
			reclaimReason: "merged",
		}),
		entry(idle.instance.canonicalPath, 0, {
			reclaim: idle,
			reclaimReason: "no_session",
		}),
		entry(running.instance.canonicalPath, 12, { reclaim: running }),
		entry(elsewhere.instance.canonicalPath, 0, { reclaim: elsewhere }),
		entry(`${REPO}/.worktrees/by-hand`, 3, { branch: "by-hand" }),
		entry(`${REPO}/.worktrees/empty-by-hand`, 0),
	],
};

describe("storage rows", () => {
	it("lists each worktree once: removable first, then kept, then the main checkout", () => {
		expect(
			storageRows(scan, storage).map((row) => [
				row.branch,
				row.sizeBytes,
				row.status,
			]),
		).toEqual([
			["agent/merged", 32 * GIB, { kind: "removable", reason: "merged" }],
			["agent/idle", 2 * GIB, { kind: "removable", reason: "no_session" }],
			["agent/running", 12 * GIB, { kind: "kept", hold: "in_use" }],
			["by-hand", 3 * GIB, { kind: "notCreated" }],
			["agent/app-side", null, { kind: "kept", hold: "dirty" }],
			["main", 8 * GIB, { kind: "main" }],
		]);
	});

	it("shows a path only away from the default worktree folder", () => {
		const paths = Object.fromEntries(
			storageRows(scan, storage).map((row) => [row.branch, row.path]),
		);
		expect(paths["agent/merged"]).toBeNull();
		expect(paths["by-hand"]).toBeNull();
		expect(paths["agent/app-side"]).toBe("/data/runs/app-side");
		expect(paths.main).toBe(REPO);
	});

	it("follows the scan when there is no inspection yet", () => {
		expect(
			storageRows(scan).map((row) => [
				row.branch,
				row.sizeBytes,
				row.status.kind,
			]),
		).toEqual([
			["agent/merged", 32 * GIB, "removable"],
			["agent/idle", 2 * GIB, "removable"],
			["agent/running", null, "kept"],
			["agent/app-side", null, "kept"],
		]);
	});

	it("trusts a later scan over an older inspection for what may go", () => {
		const later = {
			...scan,
			checkouts: [{ ...merged, hold: "in_use" as const, sizeBytes: null }],
		};
		expect(storageRows(later, storage)[0]).toMatchObject({
			branch: "agent/merged",
			sizeBytes: 31 * GIB,
			status: { kind: "kept", hold: "in_use" },
		});
	});

	it("keeps ignored_files rows under Kept with their whole size and file names", () => {
		const digest = "a".repeat(64);
		const ignored: WorktreeReclaimCandidate = {
			...candidate(`${REPO}/.worktrees/env`, "ignored_files", 4 * GIB),
			ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
		};
		const rows = storageRows({ repositoryPath: REPO, checkouts: [ignored] });
		expect(rows).toEqual([
			{
				key: `${REPO}/.worktrees/env`,
				branch: "agent/env",
				path: null,
				sizeBytes: 4 * GIB,
				status: {
					kind: "kept",
					hold: "ignored_files",
					ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
				},
			},
		]);
	});
});
