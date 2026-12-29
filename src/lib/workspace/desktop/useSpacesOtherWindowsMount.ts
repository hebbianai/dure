import { useCallback, useMemo, useSyncExternalStore } from "react";
import {
	currentDesktopVisibilityLeases,
	DESKTOP_VISIBILITY_LEASE_TTL_MS,
	subscribeDesktopVisibilityLeases,
	syncDesktopVisibilityLeasesFromNative,
} from "@/lib/workspace/desktop/desktopVisibilityLease";

/** Refresh foreign leases from native RAM before TTL expires so healthy
 * windows whose unchanged 2s heartbeats are not broadcast never momentarily
 * drop from `mountedElsewhere`. */
const PROACTIVE_REFRESH_LEAD_MS = 1_500;
const SYNC_ERROR_RETRY_MIN_MS = 2_000;
const SYNC_ERROR_RETRY_MAX_MS = 10_000;

/** Computes the next timer delay for foreign leases: proactively refreshes each
 * lease before TTL once per `updatedAtMs`, then schedules the exact TTL expiry
 * check if the peer stalled and did not advance its heartbeat. */
function nextForeignCheckDelayMs(
	ownLabel: string,
	nowMs: number,
	refreshedAtByWindow: ReadonlyMap<string, number>,
): number | undefined {
	let earliest = Number.POSITIVE_INFINITY;
	for (const lease of currentDesktopVisibilityLeases(nowMs)) {
		if (lease.windowLabel === ownLabel) continue;
		const alreadyRefreshed =
			refreshedAtByWindow.get(lease.windowLabel) === lease.updatedAtMs;
		const targetMs = alreadyRefreshed
			? lease.updatedAtMs + DESKTOP_VISIBILITY_LEASE_TTL_MS + 1
			: lease.updatedAtMs +
				DESKTOP_VISIBILITY_LEASE_TTL_MS -
				PROACTIVE_REFRESH_LEAD_MS;
		const remaining = targetMs - nowMs;
		if (remaining < earliest) earliest = remaining;
	}
	return Number.isFinite(earliest) ? Math.max(1, earliest) : undefined;
}

/** Each window refreshes its in-memory lease every two seconds without
 * broadcasting unchanged heartbeats. Before a cached foreign lease reaches its
 * TTL, refresh from native RAM so healthy windows never drop while stalled
 * ones still expire promptly. */
function subscribeForWindow(ownLabel: string, changed: () => void): () => void {
	let disposed = false;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let retryDelayMs = SYNC_ERROR_RETRY_MIN_MS;
	const refreshedAtByWindow = new Map<string, number>();
	const scheduleCheck = (overrideDelayMs?: number) => {
		clearTimeout(timer);
		timer = undefined;
		if (disposed) return;
		const now = Date.now();
		const delay =
			overrideDelayMs ??
			nextForeignCheckDelayMs(ownLabel, now, refreshedAtByWindow);
		if (delay === undefined) return;
		timer = setTimeout(() => {
			timer = undefined;
			const checkNow = Date.now();
			const active = currentDesktopVisibilityLeases(checkNow);
			const activeLabels = new Set<string>();
			for (const lease of active) {
				if (lease.windowLabel === ownLabel) continue;
				activeLabels.add(lease.windowLabel);
				if (
					checkNow >=
					lease.updatedAtMs +
						DESKTOP_VISIBILITY_LEASE_TTL_MS -
						PROACTIVE_REFRESH_LEAD_MS
				) {
					refreshedAtByWindow.set(lease.windowLabel, lease.updatedAtMs);
				}
			}
			for (const label of [...refreshedAtByWindow.keys()]) {
				if (!activeLabels.has(label)) refreshedAtByWindow.delete(label);
			}
			void syncDesktopVisibilityLeasesFromNative().then((ok) => {
				if (disposed) return;
				changed();
				if (ok) {
					retryDelayMs = SYNC_ERROR_RETRY_MIN_MS;
					scheduleCheck();
				} else {
					const nextRetry = retryDelayMs;
					retryDelayMs = Math.min(SYNC_ERROR_RETRY_MAX_MS, retryDelayMs * 2);
					scheduleCheck(nextRetry);
				}
			});
		}, delay);
	};
	const stop = subscribeDesktopVisibilityLeases(() => {
		retryDelayMs = SYNC_ERROR_RETRY_MIN_MS;
		changed();
		scheduleCheck();
	});
	scheduleCheck();
	return () => {
		disposed = true;
		clearTimeout(timer);
		stop();
	};
}

/** A string, so that a renewed lease that says the same changes nothing. */
function mountedElsewhere(ownLabel: string): string {
	const ids = currentDesktopVisibilityLeases(Date.now())
		.filter(({ windowLabel }) => windowLabel !== ownLabel)
		.flatMap(({ desktopId, mountedDesktopIds = [] }) => [
			desktopId,
			...mountedDesktopIds,
		]);
	return JSON.stringify([...new Set(ids)].sort());
}

/** The Spaces the app's other windows have mounted now. */
export function useSpacesOtherWindowsMount(
	ownLabel: string,
): readonly string[] {
	const subscribe = useCallback(
		(changed: () => void) => subscribeForWindow(ownLabel, changed),
		[ownLabel],
	);
	const mounted = useSyncExternalStore(subscribe, () =>
		mountedElsewhere(ownLabel),
	);
	return useMemo(() => JSON.parse(mounted) as string[], [mounted]);
}
