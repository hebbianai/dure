import { useMemo, useSyncExternalStore } from "react";
import {
	currentDesktopVisibilityLeases,
	DESKTOP_VISIBILITY_LEASE_TTL_MS,
	touchesDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";

/** Each window renews its lease every two seconds. One that went without
 * taking it back is found out once the last lease heard of ran out. */
function subscribe(changed: () => void): () => void {
	let expiry: ReturnType<typeof setTimeout> | undefined;
	const waitForExpiry = () => {
		clearTimeout(expiry);
		expiry = setTimeout(changed, DESKTOP_VISIBILITY_LEASE_TTL_MS + 1);
	};
	const onStorage = (event: StorageEvent) => {
		if (!touchesDesktopVisibilityLease(event)) return;
		waitForExpiry();
		changed();
	};
	window.addEventListener("storage", onStorage);
	waitForExpiry();
	return () => {
		clearTimeout(expiry);
		window.removeEventListener("storage", onStorage);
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
	const mounted = useSyncExternalStore(subscribe, () =>
		mountedElsewhere(ownLabel),
	);
	return useMemo(() => JSON.parse(mounted) as string[], [mounted]);
}
