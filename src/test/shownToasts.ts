import { dismissToast, subscribeToast, type ToastItem } from "@/lib/toast";

/** The toasts on screen now, oldest first. */
export function shownToasts(): readonly ToastItem[] {
	let seen: readonly ToastItem[] = [];
	subscribeToast((toasts) => {
		seen = toasts;
	})();
	return seen;
}

/** Closes every toast, so that the next test starts with none. */
export function dismissShownToasts(): void {
	for (const toast of shownToasts()) dismissToast(toast.id);
}
