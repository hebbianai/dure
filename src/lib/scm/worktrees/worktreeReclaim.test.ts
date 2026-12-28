import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
	AUTO_REMOVE_OFFER_MIN_BYTES,
	AUTO_REMOVE_OFFER_MIN_COUNT,
	buildOutputBytes,
	ignoredFilesBytes,
	ignoredFilesWorktrees,
	isLowDiskSpace,
	keptWorktrees,
	parseCheckoutStorage,
	parseVolumeSpaces,
	parseWorktreeAutoRemoveMap,
	parseWorktreeReclaimOutcomes,
	parseWorktreeReclaimScan,
	reclaimScanOf,
	removableBytes,
	removableWorktrees,
	shouldOfferWorktreeAutoRemove,
	summarizeWorktreeReclaim,
	volumesOf,
	worktreeDisplayPath,
} from "@/lib/scm/worktrees/worktreeReclaim";

function instance(name: string) {
	return {
		schemaVersion: 1 as const,
		canonicalPath: `/work/app/.worktrees/${name}`,
		gitCommonDir: "/work/app/.git",
		gitDir: `/work/app/.git/worktrees/${name}`,
		instanceToken: `dwt1_${name.padEnd(32, "0").slice(0, 32).replace(/[^0-9a-f]/g, "a")}`,
	};
}

const SCAN = {
	repositoryPath: "/work/app",
	checkouts: [
		{ instance: instance("a"), branch: "run-a", hold: null, sizeBytes: 300 },
		{ instance: instance("b"), branch: null, hold: null, sizeBytes: 200 },
		{ instance: instance("c"), branch: "run-c", hold: "dirty", sizeBytes: null },
		{ instance: instance("d"), branch: "run-d", hold: "in_use", sizeBytes: null },
	],
};

describe("worktree reclaim scan", () => {
	it("splits what may go from what is kept, with the total it frees", () => {
		const scan = parseWorktreeReclaimScan(SCAN);
		expect(removableWorktrees(scan).map((checkout) => checkout.branch)).toEqual([
			"run-a",
			null,
		]);
		expect(keptWorktrees(scan).map((checkout) => checkout.hold)).toEqual([
			"dirty",
			"in_use",
		]);
		expect(removableBytes(scan)).toBe(500);
	});

	it("accepts ignored_files with file names and unknown future hold strings as kept (#4806)", () => {
		const digest = "a".repeat(64);
		const scan = parseWorktreeReclaimScan({
			repositoryPath: "/work/app",
			checkouts: [
				{
					instance: instance("e"),
					branch: "run-e",
					hold: "ignored_files",
					sizeBytes: 400,
					ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
				},
				{
					instance: instance("f"),
					branch: "run-f",
					hold: "future_reason",
					sizeBytes: null,
				},
			],
		});
		expect(removableWorktrees(scan)).toEqual([]);
		expect(ignoredFilesWorktrees(scan)).toHaveLength(1);
		expect(ignoredFilesWorktrees(scan)[0]?.ignoredFiles).toEqual({
			entries: [".env", "output/"],
			more: 2,
			digest,
		});
		expect(ignoredFilesBytes(scan)).toBe(400);
		expect(keptWorktrees(scan).map((checkout) => checkout.hold)).toEqual([
			"ignored_files",
			"future_reason",
		]);
		expect(
			parseWorktreeReclaimOutcomes(
				[
					{
						outcome: "kept",
						hold: "ignored_files",
						ignoredFiles: { entries: [".env"], more: 0, digest },
					},
					{ outcome: "kept", hold: "future_reason" },
				],
				2,
			),
		).toEqual([
			{
				outcome: "kept",
				hold: "ignored_files",
				ignoredFiles: { entries: [".env"], more: 0, digest },
			},
			{ outcome: "kept", hold: "future_reason" },
		]);
	});

	it("refuses a malformed backend answer instead of guessing", () => {
		expect(() =>
			parseWorktreeReclaimScan({
				...SCAN,
				checkouts: [{ ...SCAN.checkouts[0], hold: "" }],
			}),
		).toThrow();
		expect(() =>
			parseWorktreeReclaimScan({
				...SCAN,
				checkouts: [{ ...SCAN.checkouts[0], hold: 42 }],
			}),
		).toThrow();
		expect(() =>
			parseWorktreeReclaimScan({
				...SCAN,
				checkouts: [
					{
						...SCAN.checkouts[0],
						hold: "ignored_files",
						ignoredFiles: { entries: [123], more: 0, digest: "a".repeat(64) },
					},
				],
			}),
		).toThrow();
		expect(
			parseWorktreeReclaimScan({
				repositoryPath: "/work/app",
				checkouts: [
					{
						instance: instance("g"),
						branch: "run-g",
						hold: "ignored_files",
						sizeBytes: 100,
						ignoredFiles: { entries: [".env"], more: 0 },
					},
				],
			}).checkouts[0]?.ignoredFiles,
		).toEqual({ entries: [".env"], more: 0 });
		expect(() =>
			parseWorktreeReclaimScan({
				...SCAN,
				checkouts: [
					{
						...SCAN.checkouts[0],
						hold: "ignored_files",
						ignoredFiles: { entries: [".env"], more: 0, digest: "" },
					},
				],
			}),
		).toThrow();
		expect(() =>
			parseWorktreeReclaimScan({
				...SCAN,
				checkouts: [{ ...SCAN.checkouts[0], instance: { canonicalPath: "/x" } }],
			}),
		).toThrow();
		expect(() => parseWorktreeReclaimScan(null)).toThrow();
	});

	it("names a worktree by its path under the repository", () => {
		const [first] = parseWorktreeReclaimScan(SCAN).checkouts;
		expect(worktreeDisplayPath("/work/app", first.instance.canonicalPath)).toBe(".worktrees/a");
		expect(worktreeDisplayPath("/work/app/", first.instance.canonicalPath)).toBe(".worktrees/a");
		expect(worktreeDisplayPath("/work/ap", first.instance.canonicalPath)).toBe(first.instance.canonicalPath);
	});
});

describe("worktree reclaim outcomes", () => {
	it("totals what was freed and keeps each refusal with its worktree", () => {
		const requested = [instance("a"), instance("b"), instance("c")];
		const outcomes = parseWorktreeReclaimOutcomes(
			[
				{ outcome: "removed", freedBytes: 300 },
				{ outcome: "kept", hold: "in_use" },
				{ outcome: "failed", code: "worktree_remove_failed", message: "busy" },
			],
			requested.length,
		);
		expect(summarizeWorktreeReclaim(requested, outcomes)).toEqual({
			removed: 1,
			freedBytes: 300,
			kept: [{ instance: requested[1], hold: "in_use" }],
			failed: [{ instance: requested[2], message: "busy" }],
		});
	});

	it("requires exactly one outcome per requested worktree", () => {
		expect(() =>
			parseWorktreeReclaimOutcomes([{ outcome: "removed", freedBytes: 1 }], 2),
		).toThrow();
	});
});

// The backend's lead warning draws the same line (dure-git-checkout
// `GitCheckoutVolume::is_low`); both answer this table.
const lowDiskVectors = JSON.parse(
	readFileSync(
		fileURLToPath(
			new URL(
				"../../../../crates/dure-app/git-checkout/test-vectors/low-disk-v1.json",
				import.meta.url,
			),
		),
		"utf8",
	),
) as {
	gib: number;
	cases: { name: string; freeGib: number; totalGib: number; low: boolean }[];
};

describe("low disk space", () => {
	it.each(lowDiskVectors.cases)("$name", ({ freeGib, totalGib, low }) => {
		expect(
			isLowDiskSpace({
				freeBytes: freeGib * lowDiskVectors.gib,
				totalBytes: totalGib * lowDiskVectors.gib,
			}),
		).toBe(low);
	});

	it("never calls an unmeasured disk low", () => {
		expect(isLowDiskSpace(null)).toBe(false);
		expect(isLowDiskSpace({ freeBytes: 0, totalBytes: 0 })).toBe(false);
	});

	it("parses one answer per requested path", () => {
		expect(
			parseVolumeSpaces([{ freeBytes: 1, totalBytes: 2 }, null], 2),
		).toEqual([{ freeBytes: 1, totalBytes: 2 }, null]);
		expect(() => parseVolumeSpaces([null], 2)).toThrow();
		expect(() => parseVolumeSpaces([{ freeBytes: -1, totalBytes: 2 }], 1)).toThrow();
	});
});

const GIB = 1024 ** 3;

/** One project's inspection as dure-git-checkout serializes it. */
const STORAGE = {
	repositoryPath: "/work/app",
	volume: { id: "16777230", freeBytes: 40 * GIB, totalBytes: 400 * GIB },
	checkouts: [
		{ path: "/work/app", branch: "main", main: true, buildOutputBytes: 8 * GIB, reclaim: null, reclaimReason: null },
		{
			path: "/work/app/.worktrees/a",
			branch: "run-a",
			main: false,
			buildOutputBytes: 30 * GIB,
			reclaim: SCAN.checkouts[0],
			reclaimReason: "merged",
		},
		{
			path: "/work/app/.worktrees/d",
			branch: "run-d",
			main: false,
			buildOutputBytes: 12 * GIB,
			reclaim: SCAN.checkouts[3],
			reclaimReason: null,
		},
		{ path: "/work/app/.worktrees/by-hand", branch: "x", main: false, buildOutputBytes: 0, reclaim: null, reclaimReason: null },
	],
};

describe("checkout storage", () => {
	it("totals build output and keeps the reclaim view", () => {
		const storage = parseCheckoutStorage(STORAGE);
		expect(buildOutputBytes(storage)).toBe(50 * GIB);
		const scan = reclaimScanOf(storage);
		expect(scan.repositoryPath).toBe("/work/app");
		expect(removableWorktrees(scan).map((checkout) => checkout.branch)).toEqual(["run-a"]);
		expect(keptWorktrees(scan).map((checkout) => checkout.hold)).toEqual(["in_use"]);
	});

	it("names each volume once with the projects on it", () => {
		const storage = parseCheckoutStorage(STORAGE);
		const other = parseCheckoutStorage({ ...STORAGE, volume: { id: "2", freeBytes: 1, totalBytes: 2 } });
		const unread = parseCheckoutStorage({ ...STORAGE, volume: null });
		expect(
			volumesOf([
				{ project: "app", storage },
				{ project: "docs", storage },
				{ project: "tools", storage: other },
				{ project: "lost", storage: unread },
			]).map(({ volume, projects }) => [volume.id, projects]),
		).toEqual([
			["16777230", ["app", "docs"]],
			["2", ["tools"]],
		]);
	});

	it("refuses a malformed inspection", () => {
		expect(() => parseCheckoutStorage({ ...STORAGE, volume: { id: 1 } })).toThrow();
		expect(() =>
			parseCheckoutStorage({
				...STORAGE,
				checkouts: [{ ...STORAGE.checkouts[1], reclaimReason: "abandoned" }],
			}),
		).toThrow();
	});
});

describe("worktree auto-remove rules", () => {
	const removableCandidate = (index: number, sizeBytes: number) => ({
		instance: instance(`r${index}`),
		branch: `run-${index}`,
		hold: null,
		sizeBytes,
	});

	it("offers auto-remove strictly above 20 removable worktrees or 10 GiB", () => {
		const twenty = Array.from({ length: AUTO_REMOVE_OFFER_MIN_COUNT }, (_, i) =>
			removableCandidate(i, 1024),
		);
		expect(
			shouldOfferWorktreeAutoRemove({
				repositoryPath: "/work/app",
				checkouts: twenty,
			}),
		).toBe(false);
		expect(
			shouldOfferWorktreeAutoRemove({
				repositoryPath: "/work/app",
				checkouts: [...twenty, removableCandidate(99, 1024)],
			}),
		).toBe(true);
		expect(
			shouldOfferWorktreeAutoRemove({
				repositoryPath: "/work/app",
				checkouts: [removableCandidate(0, AUTO_REMOVE_OFFER_MIN_BYTES)],
			}),
		).toBe(false);
		expect(
			shouldOfferWorktreeAutoRemove({
				repositoryPath: "/work/app",
				checkouts: [removableCandidate(0, AUTO_REMOVE_OFFER_MIN_BYTES + 1)],
			}),
		).toBe(true);
	});

	it("parses and validates auto-remove state maps", () => {
		expect(
			parseWorktreeAutoRemoveMap({
				"/work/app": {
					enabled: true,
					offerDismissed: true,
					lastRemoved: {
						removedCount: 4,
						freedBytes: 512 * 1024 * 1024,
						removedAtMs: 1_700_000_000_000,
					},
				},
			}),
		).toEqual({
			"/work/app": {
				enabled: true,
				offerDismissed: true,
				lastRemoved: {
					removedCount: 4,
					freedBytes: 512 * 1024 * 1024,
					removedAtMs: 1_700_000_000_000,
				},
			},
		});
		expect(() =>
			parseWorktreeAutoRemoveMap({ "/work/app": { enabled: "yes" } }),
		).toThrow();
	});
});
