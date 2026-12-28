// One row per checkout for Settings → Storage (#1235) — pure rules.
//
// Each worktree appears once. A removable row shows what removing it frees
// (the whole worktree) and why it can go; any other row shows the build
// output it holds and why it stays. Removable rows come first, largest
// first, then the kept ones, then the main checkout. A path is shown only
// when the checkout is not where Dure puts worktrees.

import {
	type CheckoutStorage,
	type CheckoutStorageEntry,
	type WorktreeIgnoredFiles,
	type WorktreeReclaimCandidate,
	type WorktreeReclaimHold,
	type WorktreeReclaimReason,
	type WorktreeReclaimScan,
	worktreeDisplayPath,
} from "@/lib/scm/worktrees/worktreeReclaim";

export type StorageRowStatus =
	| { kind: "removable"; reason: WorktreeReclaimReason | null }
	| {
			kind: "kept";
			hold: WorktreeReclaimHold;
			ignoredFiles?: WorktreeIgnoredFiles;
	  }
	/** A worktree Dure did not create: never removed, listed for its build output. */
	| { kind: "notCreated" }
	| { kind: "main" };

export interface StorageRow {
	key: string;
	branch: string | null;
	/** Shown only when the checkout is not in the default location. */
	path: string | null;
	/** What removing frees for a removable row; build output otherwise. */
	sizeBytes: number | null;
	status: StorageRowStatus;
}

/** Where Dure creates worktrees: one folder directly under `.worktrees/`. */
function nonDefaultPath(repositoryPath: string, path: string): string | null {
	const shown = worktreeDisplayPath(repositoryPath, path);
	return /^\.worktrees\/[^/\\]+$/u.test(shown) ? null : shown;
}

function candidateRow(
	repositoryPath: string,
	candidate: WorktreeReclaimCandidate,
	entry: CheckoutStorageEntry | undefined,
): StorageRow {
	const path = candidate.instance.canonicalPath;
	const base = {
		key: path,
		branch: candidate.branch,
		path: nonDefaultPath(repositoryPath, path),
	};
	if (candidate.hold === null) {
		return {
			...base,
			sizeBytes: candidate.sizeBytes,
			status: { kind: "removable", reason: entry?.reclaimReason ?? null },
		};
	}
	return {
		...base,
		sizeBytes:
			candidate.hold === "ignored_files" && candidate.sizeBytes !== null
				? candidate.sizeBytes
				: entry && entry.buildOutputBytes > 0
					? entry.buildOutputBytes
					: null,
		status: {
			kind: "kept",
			hold: candidate.hold,
			...(candidate.ignoredFiles
				? { ignoredFiles: candidate.ignoredFiles }
				: {}),
		},
	};
}

const ORDER: Record<StorageRowStatus["kind"], number> = {
	removable: 0,
	kept: 1,
	notCreated: 1,
	main: 2,
};

/** The rows of one project: the scan decides what may go now; the latest
 *  inspection, when there is one, adds sizes, reasons and the checkouts Dure
 *  did not create. */
export function storageRows(
	scan: WorktreeReclaimScan,
	storage?: CheckoutStorage,
): StorageRow[] {
	const repositoryPath = scan.repositoryPath;
	const entries = new Map(
		(storage?.checkouts ?? []).map((entry) => [entry.path, entry]),
	);
	const rows = scan.checkouts.map((candidate) =>
		candidateRow(
			repositoryPath,
			candidate,
			entries.get(candidate.instance.canonicalPath),
		),
	);
	const listed = new Set(rows.map((row) => row.key));
	for (const entry of storage?.checkouts ?? []) {
		if (
			listed.has(entry.path) ||
			entry.reclaim ||
			entry.buildOutputBytes === 0
		) {
			continue;
		}
		rows.push({
			key: entry.path,
			branch: entry.branch,
			path: entry.main
				? entry.path
				: nonDefaultPath(repositoryPath, entry.path),
			sizeBytes: entry.buildOutputBytes,
			status: entry.main ? { kind: "main" } : { kind: "notCreated" },
		});
	}
	return rows.sort(
		(left, right) =>
			ORDER[left.status.kind] - ORDER[right.status.kind] ||
			(right.sizeBytes ?? 0) - (left.sizeBytes ?? 0),
	);
}
