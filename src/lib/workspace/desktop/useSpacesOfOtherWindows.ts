import { useEffect, useState } from "react";
import {
	currentDesktopVisibilityLeases,
	DESKTOP_VISIBILITY_LEASE_TTL_MS,
	touchesDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";

/** The Spaces the app's other windows had in front since they opened, seen
 * here. A window keeps following a Space it left (WorkspaceDeck), so one
 * counts until its window is gone. */
export function useSpacesOfOtherWindows(ownLabel: string): readonly string[] {
	const [spaces, setSpaces] = useState<readonly string[]>([]);
	useEffect(() => {
		let opened: ReadonlyMap<string, ReadonlySet<string>> = new Map();
		let expiry: ReturnType<typeof setTimeout> | undefined;
		const read = () => {
			clearTimeout(expiry);
			const leases = currentDesktopVisibilityLeases(Date.now()).filter(
				({ windowLabel }) => windowLabel !== ownLabel,
			);
			opened = new Map(
				leases.map(({ windowLabel, desktopId }) => [
					windowLabel,
					new Set([...(opened.get(windowLabel) ?? []), desktopId]),
				]),
			);
			const next = [...new Set([...opened.values()].flatMap((ids) => [...ids]))];
			setSpaces((now) =>
				now.length === next.length && next.every((id) => now.includes(id))
					? now
					: next,
			);
			// Each window renews its lease every two seconds. One that went
			// without taking it back is found out once the lease ran out.
			if (leases.length > 0) {
				expiry = setTimeout(read, DESKTOP_VISIBILITY_LEASE_TTL_MS + 1);
			}
		};
		const onStorage = (event: StorageEvent) => {
			if (touchesDesktopVisibilityLease(event)) read();
		};
		window.addEventListener("storage", onStorage);
		read();
		return () => {
			clearTimeout(expiry);
			window.removeEventListener("storage", onStorage);
		};
	}, [ownLabel]);
	return spaces;
}
