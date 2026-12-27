import { useMemo, useSyncExternalStore } from "react";
import {
	DESKTOP_VISIBILITY_LEASE_TTL_MS,
	desktopVisibilityLeaseStorageKey,
	parseDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";

const LEASE_PREFIX = desktopVisibilityLeaseStorageKey("");

/** Each window renews its lease every two seconds. One that went without
 * taking its lease back is found out once the last lease heard of ran out. */
function subscribe(changed: () => void): () => void {
	let expiry: ReturnType<typeof setTimeout> | undefined;
	const recheck = () => {
		clearTimeout(expiry);
		expiry = setTimeout(changed, DESKTOP_VISIBILITY_LEASE_TTL_MS + 1);
		changed();
	};
	const onStorage = (event: StorageEvent) => {
		if (event.key === null || event.key.startsWith(LEASE_PREFIX)) recheck();
	};
	window.addEventListener("storage", onStorage);
	recheck();
	return () => {
		clearTimeout(expiry);
		window.removeEventListener("storage", onStorage);
	};
}

/** A string, so that a renewed lease that says the same changes nothing. */
function shownElsewhere(ownLabel: string): string {
	const now = Date.now();
	const shown = new Set<string>();
	for (let index = 0; index < localStorage.length; index += 1) {
		const key = localStorage.key(index);
		if (!key?.startsWith(LEASE_PREFIX)) continue;
		const lease = parseDesktopVisibilityLease(localStorage.getItem(key));
		if (
			lease?.visible &&
			lease.windowLabel !== ownLabel &&
			now - lease.updatedAtMs <= DESKTOP_VISIBILITY_LEASE_TTL_MS
		) {
			shown.add(lease.desktopId);
		}
	}
	return JSON.stringify([...shown].sort());
}

/** The Spaces the app's other windows have in front now. */
export function useSpacesOtherWindowsShow(
	ownLabel: string,
): readonly string[] {
	const shown = useSyncExternalStore(subscribe, () => shownElsewhere(ownLabel));
	return useMemo(() => JSON.parse(shown) as string[], [shown]);
}
