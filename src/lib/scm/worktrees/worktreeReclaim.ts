// Finished Run worktrees offered back to the disk (#623) — pure rules.
//
// The backend's checkout authority decides which linked worktrees it created
// and whether each may go; this module only parses its answer, totals it and
// decides when free space is low enough to say so.

import {
	type GitCheckoutInstanceV1,
	isGitCheckoutInstanceV1,
} from "@/lib/scm/worktrees/gitCheckoutInstance";
import type { Project } from "@/types";

/** Projects whose worktrees this machine can scan: registered, local, Git. */
export function localRepositoryProjects(projects: readonly Project[]): Project[] {
	return projects.filter((project) => project.kind === "local" && project.isRepo);
}

/** Known reasons a worktree the product created is kept. */
type KnownWorktreeReclaimHold =
	| "in_use"
	| "locked"
	| "contains_checkout"
	| "dirty"
	| "detached_unreachable"
	| "ignored_files"
	| "unavailable";

/** Why a worktree the product created is kept. Unknown non-empty strings are
 *  preserved so an app that doesn't know a newer reason still reads the answer
 *  and keeps the worktree. */
export type WorktreeReclaimHold = KnownWorktreeReclaimHold | (string & {});

/** Non-regenerable Git-ignored entries that keep a worktree from plain
 *  removal: the first few paths to show the person, how many more exist, and
 *  a digest over all kept entries so opt-in removal only deletes what was shown. */
export interface WorktreeIgnoredFiles {
	entries: string[];
	more: number;
	digest?: string;
}

export interface WorktreeReclaimCandidate {
	instance: GitCheckoutInstanceV1;
	/** Checked-out branch; null when HEAD is detached. */
	branch: string | null;
	/** null when it may be removed. */
	hold: WorktreeReclaimHold | null;
	/** Bytes removal frees; measured for removable worktrees and those held
	 *  only for ignored files. */
	sizeBytes: number | null;
	/** Present when hold is "ignored_files". */
	ignoredFiles?: WorktreeIgnoredFiles;
}

export interface WorktreeReclaimScan {
	repositoryPath: string;
	checkouts: WorktreeReclaimCandidate[];
}

export type WorktreeReclaimOutcome =
	| { outcome: "removed"; freedBytes: number }
	| {
			outcome: "kept";
			hold: WorktreeReclaimHold;
			ignoredFiles?: WorktreeIgnoredFiles;
	  }
	| { outcome: "failed"; code: string; message: string };

function record(value: unknown): Record<string, unknown> | null {
	return value && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: null;
}

function isHold(value: unknown): value is WorktreeReclaimHold {
	return typeof value === "string" && value.length > 0;
}

function isByteCount(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function parseIgnoredFiles(value: unknown): WorktreeIgnoredFiles | undefined {
	if (value === undefined || value === null) return undefined;
	const parsed = record(value);
	if (
		!parsed ||
		!Array.isArray(parsed.entries) ||
		!parsed.entries.every(
			(entry): entry is string => typeof entry === "string" && entry.length > 0,
		) ||
		!isByteCount(parsed.more) ||
		!(
			parsed.digest === undefined ||
			(typeof parsed.digest === "string" && parsed.digest.length > 0)
		)
	) {
		throw new Error("Invalid worktree ignored files");
	}
	return {
		entries: parsed.entries,
		more: parsed.more,
		...(parsed.digest !== undefined ? { digest: parsed.digest } : {}),
	};
}

function parseCandidate(value: unknown): WorktreeReclaimCandidate {
	const candidate = record(value);
	if (
		!candidate ||
		!isGitCheckoutInstanceV1(candidate.instance) ||
		!(candidate.branch === null || typeof candidate.branch === "string") ||
		!(candidate.hold === null || isHold(candidate.hold)) ||
		!(candidate.sizeBytes === null || isByteCount(candidate.sizeBytes))
	) {
		throw new Error("Invalid worktree reclaim candidate");
	}
	const ignoredFiles = parseIgnoredFiles(candidate.ignoredFiles);
	return {
		instance: candidate.instance,
		branch: candidate.branch,
		hold: candidate.hold,
		sizeBytes: candidate.sizeBytes,
		...(ignoredFiles ? { ignoredFiles } : {}),
	};
}

/** Parses one project's scan at the IPC boundary. */
export function parseWorktreeReclaimScan(value: unknown): WorktreeReclaimScan {
	const scan = record(value);
	if (
		!scan ||
		typeof scan.repositoryPath !== "string" ||
		!Array.isArray(scan.checkouts)
	) {
		throw new Error("Invalid worktree reclaim scan");
	}
	return {
		repositoryPath: scan.repositoryPath,
		checkouts: scan.checkouts.map(parseCandidate),
	};
}

function parseOutcome(value: unknown): WorktreeReclaimOutcome {
	const outcome = record(value);
	if (outcome?.outcome === "removed" && isByteCount(outcome.freedBytes)) {
		return { outcome: "removed", freedBytes: outcome.freedBytes };
	}
	if (outcome?.outcome === "kept" && isHold(outcome.hold)) {
		const ignoredFiles = parseIgnoredFiles(outcome.ignoredFiles);
		return {
			outcome: "kept",
			hold: outcome.hold,
			...(ignoredFiles ? { ignoredFiles } : {}),
		};
	}
	if (
		outcome?.outcome === "failed" &&
		typeof outcome.code === "string" &&
		typeof outcome.message === "string"
	) {
		return { outcome: "failed", code: outcome.code, message: outcome.message };
	}
	throw new Error("Invalid worktree reclaim outcome");
}

/** One outcome per requested worktree, in request order. */
export function parseWorktreeReclaimOutcomes(
	value: unknown,
	requested: number,
): WorktreeReclaimOutcome[] {
	if (!Array.isArray(value) || value.length !== requested) {
		throw new Error("Invalid worktree reclaim outcomes");
	}
	return value.map(parseOutcome);
}

export function removableWorktrees(
	scan: WorktreeReclaimScan,
): WorktreeReclaimCandidate[] {
	return scan.checkouts.filter((checkout) => checkout.hold === null);
}

export function keptWorktrees(
	scan: WorktreeReclaimScan,
): (WorktreeReclaimCandidate & { hold: WorktreeReclaimHold })[] {
	return scan.checkouts.filter(
		(checkout): checkout is WorktreeReclaimCandidate & {
			hold: WorktreeReclaimHold;
		} => checkout.hold !== null,
	);
}

export function removableBytes(scan: WorktreeReclaimScan): number {
	return removableWorktrees(scan).reduce(
		(total, checkout) => total + (checkout.sizeBytes ?? 0),
		0,
	);
}

export function ignoredFilesWorktrees(
	scan: WorktreeReclaimScan,
): WorktreeReclaimCandidate[] {
	return scan.checkouts.filter((checkout) => checkout.hold === "ignored_files");
}

export function ignoredFilesBytes(scan: WorktreeReclaimScan): number {
	return ignoredFilesWorktrees(scan).reduce(
		(total, checkout) => total + (checkout.sizeBytes ?? 0),
		0,
	);
}

/** A checkout's path under the repository root when it lies there
 *  (`.worktrees/name`), otherwise its full path. */
export function worktreeDisplayPath(repositoryPath: string, path: string): string {
	const root = repositoryPath.replace(/[\\/]+$/, "");
	const rest = path.slice(root.length);
	return path.startsWith(root) && /^[\\/]/.test(rest) && rest.length > 1
		? rest.slice(1)
		: path;
}

export interface WorktreeReclaimSummary {
	removed: number;
	freedBytes: number;
	/** Each worktree that changed since it was offered, with its reason. */
	kept: {
		instance: GitCheckoutInstanceV1;
		hold: WorktreeReclaimHold;
		ignoredFiles?: WorktreeIgnoredFiles;
	}[];
	failed: { instance: GitCheckoutInstanceV1; message: string }[];
}

export function summarizeWorktreeReclaim(
	requested: readonly GitCheckoutInstanceV1[],
	outcomes: readonly WorktreeReclaimOutcome[],
): WorktreeReclaimSummary {
	const summary: WorktreeReclaimSummary = {
		removed: 0,
		freedBytes: 0,
		kept: [],
		failed: [],
	};
	outcomes.forEach((outcome, index) => {
		const instance = requested[index];
		if (outcome.outcome === "removed") {
			summary.removed += 1;
			summary.freedBytes += outcome.freedBytes;
		} else if (outcome.outcome === "kept") {
			summary.kept.push({
				instance,
				hold: outcome.hold,
				...(outcome.ignoredFiles ? { ignoredFiles: outcome.ignoredFiles } : {}),
			});
		} else {
			summary.failed.push({ instance, message: outcome.message });
		}
	});
	return summary;
}

const GIB = 1024 ** 3;
/** A release build of the desktop app alone needs well over 10 GiB. */
const LOW_DISK_FREE_BYTES = 20 * GIB;
/** On a small disk, a tenth of it is the line instead. */
const LOW_DISK_FREE_FRACTION = 0.1;

/** Offer automatic removal once, in place, when a project has more than 20
 *  removable finished worktrees or more than 10 GiB in them (#4806). */
export const AUTO_REMOVE_OFFER_MIN_COUNT = 20;
export const AUTO_REMOVE_OFFER_MIN_BYTES = 10 * GIB;

interface WorktreeAutoRemoveHistory {
	removedCount: number;
	freedBytes: number;
	removedAtMs: number;
}

export interface WorktreeAutoRemoveProjectState {
	enabled: boolean;
	offerDismissed: boolean;
	lastRemoved?: WorktreeAutoRemoveHistory;
}

export function shouldOfferWorktreeAutoRemove(
	scan: WorktreeReclaimScan,
): boolean {
	const removable = removableWorktrees(scan);
	return (
		removable.length > AUTO_REMOVE_OFFER_MIN_COUNT ||
		removableBytes(scan) > AUTO_REMOVE_OFFER_MIN_BYTES
	);
}

export function parseWorktreeAutoRemoveState(
	value: unknown,
): WorktreeAutoRemoveProjectState {
	const entry = record(value);
	if (
		!entry ||
		typeof entry.enabled !== "boolean" ||
		typeof entry.offerDismissed !== "boolean"
	) {
		throw new Error("Invalid worktree auto-remove state");
	}
	let lastRemoved: WorktreeAutoRemoveHistory | undefined;
	if (entry.lastRemoved !== undefined && entry.lastRemoved !== null) {
		const history = record(entry.lastRemoved);
		if (
			!history ||
			!isByteCount(history.removedCount) ||
			!isByteCount(history.freedBytes) ||
			typeof history.removedAtMs !== "number" ||
			!Number.isSafeInteger(history.removedAtMs)
		) {
			throw new Error("Invalid worktree auto-remove history");
		}
		lastRemoved = {
			removedCount: history.removedCount,
			freedBytes: history.freedBytes,
			removedAtMs: history.removedAtMs,
		};
	}
	return {
		enabled: entry.enabled,
		offerDismissed: entry.offerDismissed,
		...(lastRemoved ? { lastRemoved } : {}),
	};
}

export function parseWorktreeAutoRemoveMap(
	value: unknown,
): Record<string, WorktreeAutoRemoveProjectState> {
	const map = record(value);
	if (!map) {
		throw new Error("Invalid worktree auto-remove response");
	}
	const result: Record<string, WorktreeAutoRemoveProjectState> = {};
	for (const [path, entry] of Object.entries(map)) {
		result[path] = parseWorktreeAutoRemoveState(entry);
	}
	return result;
}

export interface VolumeSpace {
	freeBytes: number;
	totalBytes: number;
}

/** Low means below 20 GiB free, or below a tenth of a disk smaller than
 *  200 GiB. A disk Dure could not measure is never called low. */
export function isLowDiskSpace(space: VolumeSpace | null): boolean {
	if (!space || space.totalBytes <= 0) return false;
	return (
		space.freeBytes <
		Math.min(LOW_DISK_FREE_BYTES, space.totalBytes * LOW_DISK_FREE_FRACTION)
	);
}

export function parseVolumeSpaces(
	value: unknown,
	requested: number,
): (VolumeSpace | null)[] {
	if (!Array.isArray(value) || value.length !== requested) {
		throw new Error("Invalid volume space response");
	}
	return value.map((entry) => {
		if (entry === null) return null;
		const space = record(entry);
		if (!space || !isByteCount(space.freeBytes) || !isByteCount(space.totalBytes)) {
			throw new Error("Invalid volume space");
		}
		return { freeBytes: space.freeBytes, totalBytes: space.totalBytes };
	});
}

/** Why a removable worktree can go. */
export type WorktreeReclaimReason = "merged" | "no_session";

/** One checkout of a project and the build output it holds. */
export interface CheckoutStorageEntry {
	path: string;
	branch: string | null;
	/** The project's own checkout rather than a linked worktree. */
	main: boolean;
	buildOutputBytes: number;
	/** Present for a worktree Dure created. */
	reclaim: WorktreeReclaimCandidate | null;
	reclaimReason: WorktreeReclaimReason | null;
}

export interface CheckoutStorage {
	repositoryPath: string;
	/** The volume holding the project; null when it couldn't be read. */
	volume: (VolumeSpace & { id: string }) | null;
	checkouts: CheckoutStorageEntry[];
}

function parseStorageEntry(value: unknown): CheckoutStorageEntry {
	const entry = record(value);
	if (
		!entry ||
		typeof entry.path !== "string" ||
		!(entry.branch === null || typeof entry.branch === "string") ||
		typeof entry.main !== "boolean" ||
		!isByteCount(entry.buildOutputBytes) ||
		!(entry.reclaimReason === null ||
			entry.reclaimReason === "merged" ||
			entry.reclaimReason === "no_session")
	) {
		throw new Error("Invalid checkout storage entry");
	}
	return {
		path: entry.path,
		branch: entry.branch,
		main: entry.main,
		buildOutputBytes: entry.buildOutputBytes,
		reclaim: entry.reclaim === null ? null : parseCandidate(entry.reclaim),
		reclaimReason: entry.reclaimReason,
	};
}

/** Parses one project's storage inspection at the IPC boundary. */
export function parseCheckoutStorage(value: unknown): CheckoutStorage {
	const storage = record(value);
	const volume = record(storage?.volume);
	if (
		!storage ||
		typeof storage.repositoryPath !== "string" ||
		!Array.isArray(storage.checkouts) ||
		!(
			storage.volume === null ||
			(volume &&
				typeof volume.id === "string" &&
				isByteCount(volume.freeBytes) &&
				isByteCount(volume.totalBytes))
		)
	) {
		throw new Error("Invalid checkout storage");
	}
	return {
		repositoryPath: storage.repositoryPath,
		volume: volume
			? {
					id: volume.id as string,
					freeBytes: volume.freeBytes as number,
					totalBytes: volume.totalBytes as number,
				}
			: null,
		checkouts: storage.checkouts.map(parseStorageEntry),
	};
}

/** The reclaim view of an inspection: the same list a scan returns. */
export function reclaimScanOf(storage: CheckoutStorage): WorktreeReclaimScan {
	return {
		repositoryPath: storage.repositoryPath,
		checkouts: storage.checkouts.flatMap((entry) =>
			entry.reclaim ? [entry.reclaim] : [],
		),
	};
}

export function buildOutputBytes(storage: CheckoutStorage): number {
	return storage.checkouts.reduce(
		(total, entry) => total + entry.buildOutputBytes,
		0,
	);
}

/** Each volume once, with the projects on it, in the order given. */
export function volumesOf<T>(
	projects: readonly { project: T; storage: CheckoutStorage }[],
): { volume: VolumeSpace & { id: string }; projects: T[] }[] {
	const volumes = new Map<
		string,
		{ volume: VolumeSpace & { id: string }; projects: T[] }
	>();
	for (const { project, storage } of projects) {
		if (!storage.volume) continue;
		const known = volumes.get(storage.volume.id);
		if (known) known.projects.push(project);
		else volumes.set(storage.volume.id, { volume: storage.volume, projects: [project] });
	}
	return [...volumes.values()];
}
