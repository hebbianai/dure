// Finished-worktree scans per local project and the low-disk offer (#623),
// with the build output Settings → Storage shows (#1235).
//
// Settings → Storage and the low-disk notice read one state: a scan made for
// the notice is the list the page opens on, and a removal on the page clears
// the notice. The notice scans only the reclaim list; the page inspects, which
// also walks each checkout's build output. A later scan keeps the last
// inspection's sizes. The backend's checkout authority owns every decision;
// this only remembers its latest answers for the window.

import {
	dismissWorktreeAutoRemoveOffer,
	inspectCheckoutStorage,
	readWorktreeAutoRemove,
	reclaimWorktrees,
	scanReclaimableWorktrees,
	setWorktreeAutoRemove,
} from "@/lib/ipc";
import { createValueStore } from "@/lib/state/broadcast";
import { useStore } from "@/store";
import {
	type CheckoutStorage,
	ignoredFilesWorktrees,
	reclaimScanOf,
	removableBytes,
	removableWorktrees,
	summarizeWorktreeReclaim,
	type WorktreeAutoRemoveProjectState,
	type WorktreeReclaimScan,
	type WorktreeReclaimSummary,
} from "@/lib/scm/worktrees/worktreeReclaim";

/** What one look at a project found: the reclaim list, and its build output
 *  when the page asked. */
interface ProjectReading {
	scan: WorktreeReclaimScan;
	storage?: CheckoutStorage;
}

export type ProjectWorktreeReclaim =
	| { status: "scanning"; scan?: WorktreeReclaimScan; storage?: CheckoutStorage }
	| {
			status: "ready";
			scan: WorktreeReclaimScan;
			storage?: CheckoutStorage;
			scannedAtMs: number;
			/** The last removal's result, until the next one. */
			summary?: WorktreeReclaimSummary;
	  }
	| { status: "removing"; scan: WorktreeReclaimScan; storage?: CheckoutStorage }
	| {
			status: "error";
			message: string;
			scan?: WorktreeReclaimScan;
			storage?: CheckoutStorage;
	  };

/** Projects on a volume whose free space is low, and how much is left. */
export interface LowDiskSpace {
	projectPaths: readonly string[];
	freeBytes: number;
}

export interface WorktreeReclaimState {
	/** Keyed by the project's registered local path. */
	projects: Readonly<Record<string, ProjectWorktreeReclaim>>;
	/** Per-project automatic finished-worktree removal preferences and quiet
	 *  last-removed summaries, keyed by registered local path (#4806). */
	autoRemove: Readonly<Record<string, WorktreeAutoRemoveProjectState>>;
	autoRemoveLoaded: Readonly<Record<string, boolean>>;
	autoRemoveBusy: Readonly<Record<string, boolean>>;
	autoRemoveError: Readonly<Record<string, string>>;
	lowDisk: LowDiskSpace | null;
	/** The person closed the notice; it returns after space recovers and runs
	 *  low again, or after the app restarts. */
	lowDiskDismissed: boolean;
}

const store = createValueStore<WorktreeReclaimState>({
	projects: {},
	autoRemove: {},
	autoRemoveLoaded: {},
	autoRemoveBusy: {},
	autoRemoveError: {},
	lowDisk: null,
	lowDiskDismissed: false,
});

/** Monotonic mutation epoch per project path so an earlier in-flight read
 *  never overwrites a newer user toggle or dismissal. */
const autoRemoveEpoch = new Map<string, number>();

export const subscribeWorktreeReclaim = store.subscribe;
export const getWorktreeReclaimState = store.get;

function setProject(path: string, next: ProjectWorktreeReclaim): void {
	const state = store.get();
	store.set({ ...state, projects: { ...state.projects, [path]: next } });
}

function lastScan(path: string): WorktreeReclaimScan | undefined {
	return store.get().projects[path]?.scan;
}

function lastStorage(path: string): CheckoutStorage | undefined {
	return store.get().projects[path]?.storage;
}

function message(cause: unknown): string {
	return cause instanceof Error ? cause.message : String(cause);
}

/** Every local project folder the person registered: the checkout authority
 *  keeps a worktree that holds one. */
function registeredProjectRoots(): string[] {
	return useStore
		.getState()
		.projects.filter((project) => project.kind === "local")
		.map((project) => project.path);
}

/** One look per project at a time; a second request waits on the first. */
const scansInFlight = new Map<string, Promise<void>>();

function refreshProject(
	path: string,
	read: () => Promise<ProjectReading>,
): Promise<void> {
	const running = scansInFlight.get(path);
	if (running) return running;
	const current = store.get().projects[path];
	if (current?.status === "removing") return Promise.resolve();
	const summary = current?.status === "ready" ? current.summary : undefined;
	setProject(path, {
		status: "scanning",
		scan: lastScan(path),
		storage: lastStorage(path),
	});
	const refresh = read()
		.then(({ scan, storage }) =>
			setProject(path, {
				status: "ready",
				scan,
				storage: storage ?? lastStorage(path),
				scannedAtMs: Date.now(),
				...(summary ? { summary } : {}),
			}),
		)
		.catch((cause) =>
			setProject(path, {
				status: "error",
				message: message(cause),
				scan: lastScan(path),
				storage: lastStorage(path),
			}),
		)
		.finally(() => scansInFlight.delete(path));
	scansInFlight.set(path, refresh);
	return refresh;
}

/** The reclaim list alone; no build output is walked. */
export function scanProjectWorktrees(path: string): Promise<void> {
	return refreshProject(path, async () => ({
		scan: await scanReclaimableWorktrees(path, registeredProjectRoots()),
	}));
}

/** The reclaim list with every checkout's build output and the free space of
 *  its volume. */
export function inspectProjectStorage(path: string): Promise<void> {
	return refreshProject(path, async () => {
		const storage = await inspectCheckoutStorage(path, registeredProjectRoots());
		return { scan: reclaimScanOf(storage), storage };
	});
}

async function reclaimSelected(
	path: string,
	includeIgnored: boolean,
): Promise<void> {
	const current = store.get().projects[path];
	if (current?.status !== "ready") return;
	const selected = includeIgnored
		? ignoredFilesWorktrees(current.scan).filter((checkout) =>
				Boolean(checkout.ignoredFiles?.digest),
			)
		: removableWorktrees(current.scan);
	const instances = selected.map((checkout) => checkout.instance);
	const digests = includeIgnored
		? selected.flatMap((checkout) =>
				checkout.ignoredFiles?.digest ? [checkout.ignoredFiles.digest] : [],
			)
		: [];
	if (instances.length === 0) return;
	setProject(path, {
		status: "removing",
		scan: current.scan,
		storage: current.storage,
	});
	let summary: WorktreeReclaimSummary;
	try {
		summary = summarizeWorktreeReclaim(
			instances,
			await reclaimWorktrees(
				path,
				instances,
				registeredProjectRoots(),
				digests,
			),
		);
	} catch (cause) {
		setProject(path, {
			status: "error",
			message: message(cause),
			scan: current.scan,
			storage: current.storage,
		});
		return;
	}
	setProject(path, { ...current, summary });
	// Look again the way the page last looked.
	await (current.storage ? inspectProjectStorage : scanProjectWorktrees)(path);
}

/** Remove every clean worktree the latest scan offered, then look again. */
export function reclaimProjectWorktrees(path: string): Promise<void> {
	return reclaimSelected(path, false);
}

/** Remove every worktree held solely for ignored files, after the person has
 *  seen their names, then look again. */
export function reclaimIgnoredProjectWorktrees(path: string): Promise<void> {
	return reclaimSelected(path, true);
}

export function setLowDiskSpace(lowDisk: LowDiskSpace | null): void {
	const state = store.get();
	store.set({
		...state,
		lowDisk,
		lowDiskDismissed: lowDisk ? state.lowDiskDismissed : false,
	});
}

export function dismissLowDiskNotice(): void {
	store.set({ ...store.get(), lowDiskDismissed: true });
}

export interface LowDiskOffer {
	freeBytes: number;
	projectPaths: string[];
	count: number;
	bytes: number;
}

/** What the notice offers: the removable worktrees in the projects on a low
 *  volume. Nothing to remove means no notice. */
export function lowDiskOffer(state: WorktreeReclaimState): LowDiskOffer | null {
	if (!state.lowDisk || state.lowDiskDismissed) return null;
	const offer: LowDiskOffer = {
		freeBytes: state.lowDisk.freeBytes,
		projectPaths: [],
		count: 0,
		bytes: 0,
	};
	for (const path of state.lowDisk.projectPaths) {
		const project = state.projects[path];
		if (project?.status !== "ready") continue;
		const count = removableWorktrees(project.scan).length;
		if (count === 0) continue;
		offer.projectPaths.push(path);
		offer.count += count;
		offer.bytes += removableBytes(project.scan);
	}
	return offer.count > 0 ? offer : null;
}

/** Loads per-project auto-remove settings and quiet history for `paths`.
 *  Drops stale reads for any path mutated while this load was in flight, and
 *  records read errors rather than leaving the switch enabled on unknown state. */
export async function loadWorktreeAutoRemove(
	paths: readonly string[],
): Promise<void> {
	if (paths.length === 0) return;
	const epochs = new Map(
		paths.map((path) => [path, autoRemoveEpoch.get(path) ?? 0]),
	);
	try {
		const loaded = await readWorktreeAutoRemove(paths);
		const state = store.get();
		const nextAutoRemove = { ...state.autoRemove };
		const nextLoaded = { ...state.autoRemoveLoaded };
		const nextErrors = { ...state.autoRemoveError };
		for (const path of paths) {
			if ((autoRemoveEpoch.get(path) ?? 0) !== epochs.get(path)) continue;
			if (loaded[path]) {
				nextAutoRemove[path] = loaded[path];
				nextLoaded[path] = true;
				delete nextErrors[path];
			}
		}
		store.set({
			...state,
			autoRemove: nextAutoRemove,
			autoRemoveLoaded: nextLoaded,
			autoRemoveError: nextErrors,
		});
	} catch (cause) {
		const state = store.get();
		const nextErrors = { ...state.autoRemoveError };
		for (const path of paths) {
			if ((autoRemoveEpoch.get(path) ?? 0) !== epochs.get(path)) continue;
			nextErrors[path] = message(cause);
		}
		store.set({ ...state, autoRemoveError: nextErrors });
	}
}

async function mutateAutoRemove(
	path: string,
	action: () => Promise<WorktreeAutoRemoveProjectState>,
): Promise<void> {
	const before = store.get();
	if (before.autoRemoveBusy[path]) return;
	autoRemoveEpoch.set(path, (autoRemoveEpoch.get(path) ?? 0) + 1);
	const { [path]: _cleared, ...restErrors } = before.autoRemoveError;
	store.set({
		...before,
		autoRemoveBusy: { ...before.autoRemoveBusy, [path]: true },
		autoRemoveError: restErrors,
	});
	try {
		const updated = await action();
		const state = store.get();
		const { [path]: _busy, ...restBusy } = state.autoRemoveBusy;
		store.set({
			...state,
			autoRemove: { ...state.autoRemove, [path]: updated },
			autoRemoveLoaded: { ...state.autoRemoveLoaded, [path]: true },
			autoRemoveBusy: restBusy,
		});
		// Sibling registered projects pointing into the same Git repository
		// share this setting by git_common_dir; refresh them in the background.
		const siblings = registeredProjectRoots().filter((root) => root !== path);
		if (siblings.length > 0) {
			void loadWorktreeAutoRemove(siblings);
		}
	} catch (cause) {
		const state = store.get();
		const { [path]: _busy, ...restBusy } = state.autoRemoveBusy;
		store.set({
			...state,
			autoRemoveBusy: restBusy,
			autoRemoveError: { ...state.autoRemoveError, [path]: message(cause) },
		});
	}
}

export function setProjectWorktreeAutoRemove(
	path: string,
	enabled: boolean,
): Promise<void> {
	return mutateAutoRemove(path, () => setWorktreeAutoRemove(path, enabled));
}

export function dismissProjectWorktreeAutoRemoveOffer(
	path: string,
): Promise<void> {
	return mutateAutoRemove(path, () => dismissWorktreeAutoRemoveOffer(path));
}

/** Tests only. */
export function resetWorktreeReclaimStoreForTest(): void {
	scansInFlight.clear();
	autoRemoveEpoch.clear();
	store.set({
		projects: {},
		autoRemove: {},
		autoRemoveLoaded: {},
		autoRemoveBusy: {},
		autoRemoveError: {},
		lowDisk: null,
		lowDiskDismissed: false,
	});
}
