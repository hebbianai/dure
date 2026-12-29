import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
	listNativeDesktopVisibilityLeases,
	listenNativeDesktopVisibilityLeasesChanged,
	removeNativeDesktopVisibilityLease,
	setNativeDesktopVisibilityLease,
} from "@/lib/ipc/windowVisibility";
import { isFullDesktopWindowLabel } from "@/lib/workspace/window/windowLabel";

export const DESKTOP_VISIBILITY_LEASE_TTL_MS = 7_000;
const IDENTITY_LIMIT = 512;
const MAX_MOUNTED_DESKTOPS = 256;

export interface DesktopVisibilityLease {
	schemaVersion: 1;
	windowLabel: string;
	desktopId: string;
	/** Native window visibility: visible and not minimized. */
	visible: boolean;
	/** Every Space the window has mounted: it follows their terminals itself. */
	mountedDesktopIds?: readonly string[];
	updatedAtMs: number;
}

export type DesktopVisibilityLeaseAssessment =
	| {
			complete: true;
			visibleDesktopIds: ReadonlySet<string>;
	  }
	| {
			complete: false;
			reason:
				| "no_workspace_windows"
				| "missing_window_lease"
				| "stale_window_lease";
	  };

function validIdentity(value: unknown): value is string {
	return (
		typeof value === "string" &&
		value.trim().length > 0 &&
		value.length <= IDENTITY_LIMIT
	);
}

/** The main/full desktop and popout roots render workspace panes. Diff and
 * source-control utility windows do not own a visible desktop. */
export function isDesktopWorkspaceWindowLabel(label: string): boolean {
	return isFullDesktopWindowLabel(label) || label.startsWith("win-popout-");
}

function parseLeaseValue(value: unknown): DesktopVisibilityLease | undefined {
	if (!value || typeof value !== "object" || Array.isArray(value)) {
		return undefined;
	}
	const candidate = value as Partial<DesktopVisibilityLease>;
	if (
		candidate.schemaVersion !== 1 ||
		!validIdentity(candidate.windowLabel) ||
		!validIdentity(candidate.desktopId) ||
		typeof candidate.visible !== "boolean" ||
		typeof candidate.updatedAtMs !== "number" ||
		!Number.isSafeInteger(candidate.updatedAtMs) ||
		candidate.updatedAtMs < 0
	) {
		return undefined;
	}
	const mounted: unknown = candidate.mountedDesktopIds;
	if (
		mounted !== undefined &&
		(!Array.isArray(mounted) ||
			mounted.length > MAX_MOUNTED_DESKTOPS ||
			!mounted.every(validIdentity))
	) {
		return undefined;
	}
	return {
		schemaVersion: 1,
		windowLabel: candidate.windowLabel,
		desktopId: candidate.desktopId,
		visible: candidate.visible,
		...(mounted !== undefined ? { mountedDesktopIds: [...mounted] } : {}),
		updatedAtMs: candidate.updatedAtMs,
	};
}

export function parseDesktopVisibilityLease(
	raw: string | null,
): DesktopVisibilityLease | undefined {
	if (!raw) return undefined;
	try {
		return parseLeaseValue(JSON.parse(raw));
	} catch {
		return undefined;
	}
}

function sameMountedIds(
	left: readonly string[] | undefined,
	right: readonly string[] | undefined,
): boolean {
	if (left === right) return true;
	if (!left || !right || left.length !== right.length) return false;
	return left.every((id, index) => id === right[index]);
}

function samePresentation(
	left: DesktopVisibilityLease | undefined,
	right: DesktopVisibilityLease | undefined,
): boolean {
	return (
		left !== undefined &&
		right !== undefined &&
		left.desktopId === right.desktopId &&
		left.visible === right.visible &&
		sameMountedIds(left.mountedDesktopIds, right.mountedDesktopIds)
	);
}

/** Live ephemeral visibility leases held in memory (synced via native RAM in
 * Tauri, never written to WebKit localStorage). */
const leasesByWindow = new Map<string, DesktopVisibilityLease>();
const localOwnedLabels = new Set<string>();
/** Labels whose native removal IPC is still in flight (value = monotonic
 * mutation token so a newer local write supersedes the pending removal). */
const localPendingRemoveToken = new Map<string, number>();
/** Sync generation active when a local removal settled so an older in-flight
 * native snapshot cannot resurrect the removed lease. */
const localRemovedAtSync = new Map<string, number>();
const listeners = new Set<() => void>();
let localMutationToken = 0;
let syncGeneration = 0;
let latestSyncPromise: Promise<boolean> = Promise.resolve(true);
let nativeWriteChain: Promise<void> = Promise.resolve();
let nativeListenerUsers = 0;
let nativeListenerGeneration = 0;
let stopSharedNativeListener: (() => void) | undefined;

function notifyListeners(): void {
	for (const listener of listeners) listener();
}

function inTauri(): boolean {
	if (typeof window === "undefined") return false;
	const internals = (window as unknown as Record<string, unknown>)
		.__TAURI_INTERNALS__;
	return typeof internals === "object" && internals !== null;
}

function currentTauriWindowLabel(): string | undefined {
	if (!inTauri()) return undefined;
	try {
		return getCurrentWebviewWindow().label;
	} catch {
		return undefined;
	}
}

function enqueueNativeWrite(operation: () => Promise<void>): void {
	nativeWriteChain = nativeWriteChain.then(
		() => operation().catch(() => {}),
		() => operation().catch(() => {}),
	);
}

export function resetDesktopVisibilityLeasesForTest(): void {
	leasesByWindow.clear();
	localOwnedLabels.clear();
	localPendingRemoveToken.clear();
	localRemovedAtSync.clear();
	localMutationToken = 0;
	syncGeneration = 0;
	latestSyncPromise = Promise.resolve(true);
	nativeWriteChain = Promise.resolve();
	nativeListenerUsers = 0;
	nativeListenerGeneration += 1;
	stopSharedNativeListener?.();
	stopSharedNativeListener = undefined;
	notifyListeners();
}

export function writeDesktopVisibilityLease(
	lease: DesktopVisibilityLease,
): boolean {
	const parsed = parseLeaseValue(lease);
	if (!parsed || !isDesktopWorkspaceWindowLabel(parsed.windowLabel)) {
		return false;
	}
	const previous = leasesByWindow.get(parsed.windowLabel);
	leasesByWindow.set(parsed.windowLabel, parsed);
	localOwnedLabels.add(parsed.windowLabel);
	localPendingRemoveToken.delete(parsed.windowLabel);
	localRemovedAtSync.delete(parsed.windowLabel);
	if (!samePresentation(previous, parsed)) {
		notifyListeners();
	}
	if (inTauri() && currentTauriWindowLabel() === parsed.windowLabel) {
		enqueueNativeWrite(() => setNativeDesktopVisibilityLease(parsed));
	}
	return true;
}

export function readDesktopVisibilityLease(
	windowLabel: string,
): DesktopVisibilityLease | undefined {
	const lease = leasesByWindow.get(windowLabel);
	return lease?.windowLabel === windowLabel ? lease : undefined;
}

export function removeDesktopVisibilityLease(windowLabel: string): void {
	const existed = leasesByWindow.delete(windowLabel);
	localOwnedLabels.delete(windowLabel);
	localRemovedAtSync.set(windowLabel, syncGeneration);
	if (existed) notifyListeners();
	if (inTauri() && currentTauriWindowLabel() === windowLabel) {
		const token = ++localMutationToken;
		localPendingRemoveToken.set(windowLabel, token);
		enqueueNativeWrite(async () => {
			try {
				await removeNativeDesktopVisibilityLease();
			} finally {
				if (localPendingRemoveToken.get(windowLabel) === token) {
					localPendingRemoveToken.delete(windowLabel);
					localRemovedAtSync.set(windowLabel, syncGeneration);
				}
			}
		});
	}
}

/** Refreshes the in-memory lease snapshot from the native Tauri registry.
 * Out-of-order responses are discarded while awaiting the newest in-flight
 * sync so callers never observe a stale pre-sync cache. When the native call
 * fails, remote leases are dropped so callers fail closed and returns `false`. */
export function syncDesktopVisibilityLeasesFromNative(): Promise<boolean> {
	if (!inTauri()) return Promise.resolve(true);
	const generation = ++syncGeneration;
	const run = (async (): Promise<boolean> => {
		let remote: readonly unknown[] | null;
		try {
			remote = await listNativeDesktopVisibilityLeases();
		} catch {
			if (generation !== syncGeneration) {
				return latestSyncPromise;
			}
			let dropped = false;
			for (const label of [...leasesByWindow.keys()]) {
				if (!localOwnedLabels.has(label)) {
					leasesByWindow.delete(label);
					dropped = true;
				}
			}
			if (dropped) notifyListeners();
			return false;
		}
		if (generation !== syncGeneration) {
			return latestSyncPromise;
		}
		// Mocked Tauri harness returns `null`; leave local in-memory state intact.
		if (!Array.isArray(remote)) return true;
		const next = new Map<string, DesktopVisibilityLease>();
		for (const entry of remote) {
			const parsed = parseLeaseValue(entry);
			if (!parsed || !isDesktopWorkspaceWindowLabel(parsed.windowLabel)) {
				continue;
			}
			if (localPendingRemoveToken.has(parsed.windowLabel)) continue;
			const removedAt = localRemovedAtSync.get(parsed.windowLabel);
			if (removedAt !== undefined && removedAt >= generation) continue;
			next.set(parsed.windowLabel, parsed);
		}
		for (const [label, removedAt] of [...localRemovedAtSync]) {
			if (removedAt < generation && !next.has(label)) {
				localRemovedAtSync.delete(label);
			}
		}
		// Preserve a newer synchronous lease written in this window while its IPC
		// update is still in flight.
		for (const label of localOwnedLabels) {
			const local = leasesByWindow.get(label);
			const native = next.get(label);
			if (local && (!native || local.updatedAtMs >= native.updatedAtMs)) {
				next.set(label, local);
			}
		}
		const nowMs = Date.now();
		let changed = next.size !== leasesByWindow.size;
		if (!changed) {
			for (const [label, lease] of next) {
				const previous = leasesByWindow.get(label);
				if (
					!samePresentation(previous, lease) ||
					(previous !== undefined &&
						isCurrentLease(previous, nowMs) !== isCurrentLease(lease, nowMs))
				) {
					changed = true;
					break;
				}
			}
		}
		leasesByWindow.clear();
		for (const [label, lease] of next) leasesByWindow.set(label, lease);
		if (changed) notifyListeners();
		return true;
	})();
	latestSyncPromise = run;
	return run;
}

/** Subscribes to live workspace window lease changes across windows.
 * Shares a single native event listener across all active subscribers. */
export function subscribeDesktopVisibilityLeases(
	listener: () => void,
): () => void {
	listeners.add(listener);
	const useNative = inTauri();
	if (useNative) {
		nativeListenerUsers += 1;
		if (nativeListenerUsers === 1) {
			const gen = ++nativeListenerGeneration;
			void syncDesktopVisibilityLeasesFromNative();
			void listenNativeDesktopVisibilityLeasesChanged(() => {
				if (nativeListenerGeneration === gen) {
					void syncDesktopVisibilityLeasesFromNative();
				}
			})
				.then((stop) => {
					if (nativeListenerGeneration !== gen || nativeListenerUsers === 0) {
						stop();
					} else {
						stopSharedNativeListener = stop;
						// Re-sync after the listener attaches to close the startup gap.
						void syncDesktopVisibilityLeasesFromNative();
					}
				})
				.catch(() => {});
		}
	}
	let disposed = false;
	return () => {
		if (disposed) return;
		disposed = true;
		listeners.delete(listener);
		if (useNative) {
			nativeListenerUsers = Math.max(0, nativeListenerUsers - 1);
			if (nativeListenerUsers === 0) {
				nativeListenerGeneration += 1;
				stopSharedNativeListener?.();
				stopSharedNativeListener = undefined;
			}
		}
	};
}

function isCurrentLease(lease: DesktopVisibilityLease, nowMs: number): boolean {
	return (
		lease.updatedAtMs <= nowMs &&
		nowMs - lease.updatedAtMs <= DESKTOP_VISIBILITY_LEASE_TTL_MS
	);
}

/** The current lease of every window that has one, itself included. */
export function currentDesktopVisibilityLeases(
	nowMs: number,
): readonly DesktopVisibilityLease[] {
	const leases: DesktopVisibilityLease[] = [];
	for (const lease of leasesByWindow.values()) {
		if (isCurrentLease(lease, nowMs)) leases.push(lease);
	}
	return leases;
}

export function assessDesktopVisibilityLeases(
	windowLabels: readonly string[],
	nowMs: number,
	nativeVisibleWindowLabels?: ReadonlySet<string>,
): DesktopVisibilityLeaseAssessment {
	const workspaceLabels = [
		...new Set(windowLabels.filter(isDesktopWorkspaceWindowLabel)),
	];
	if (workspaceLabels.length === 0) {
		return { complete: false, reason: "no_workspace_windows" };
	}
	const visibleDesktopIds = new Set<string>();
	for (const label of workspaceLabels) {
		const nativelyVisible = nativeVisibleWindowLabels?.has(label) === true;
		const lease = readDesktopVisibilityLease(label);
		if (!lease) {
			// A native-hidden window cannot authorize recovery. Its missing
			// publisher must not block an independently visible desktop.
			if (nativeVisibleWindowLabels !== undefined && !nativelyVisible) {
				continue;
			}
			return { complete: false, reason: "missing_window_lease" };
		}
		if (!isCurrentLease(lease, nowMs)) {
			if (nativeVisibleWindowLabels !== undefined && !nativelyVisible) {
				continue;
			}
			return { complete: false, reason: "stale_window_lease" };
		}
		// Disagreement is always protection. A publisher can lag a native
		// restore, and a native query can lag a publisher's desktop switch.
		if (lease.visible || nativelyVisible) {
			visibleDesktopIds.add(lease.desktopId);
		}
	}
	return { complete: true, visibleDesktopIds };
}
