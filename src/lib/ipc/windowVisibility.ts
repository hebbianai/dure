import { invoke } from "@tauri-apps/api/core";
import { listenWhenReady } from "@/lib/platform/tauriBridge";

const WINDOW_VISIBILITY_LEASE_CHANGED_EVENT =
	"dure://window-visibility-lease/changed";

export interface NativeDesktopVisibilityLeasePayload {
	schemaVersion: 1;
	windowLabel: string;
	desktopId: string;
	visible: boolean;
	mountedDesktopIds?: readonly string[];
	updatedAtMs: number;
}

export function setNativeDesktopVisibilityLease(
	lease: NativeDesktopVisibilityLeasePayload,
): Promise<void> {
	return invoke<void>("window_visibility_lease_set", { lease });
}

export function removeNativeDesktopVisibilityLease(): Promise<void> {
	return invoke<void>("window_visibility_lease_remove");
}

export function listNativeDesktopVisibilityLeases(): Promise<
	NativeDesktopVisibilityLeasePayload[] | null
> {
	return invoke<NativeDesktopVisibilityLeasePayload[] | null>(
		"window_visibility_leases_list",
	);
}

export function listenNativeDesktopVisibilityLeasesChanged(
	listener: () => void,
): Promise<() => void> {
	return listenWhenReady(WINDOW_VISIBILITY_LEASE_CHANGED_EVENT, () =>
		listener(),
	);
}
