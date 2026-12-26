import { DurableRehydrationCoordinator } from "@/lib/persistence/durableRehydrationCoordinator";
import { rehydrateFromDurableStorage } from "@/lib/persistence/persistStorage";
import {
	type DurableStoreBroadcastBackend,
	subscribeDurableStoreChanged,
} from "@/lib/workspace/window/durableStoreBroadcast";

/**
 * Keeps a persisted store in step with what another window saves under
 * `name`. The browser's storage event and the app's own notice
 * (`publishDurableStoreChanged`, sent by the storage's `onCommitted`) both ask
 * for the re-read, since a WebView is not always given the first. Saves that
 * come close together share one re-read, and one that cannot merge this
 * window's own changes first leaves this window as it is.
 */
export function followDurableStore(
	name: string,
	storage: Parameters<typeof rehydrateFromDurableStorage>[0],
	rehydrate: () => unknown,
	transport?: DurableStoreBroadcastBackend,
): void {
	if (typeof window === "undefined") return;
	const rereading = new DurableRehydrationCoordinator(() =>
		rehydrateFromDurableStorage(storage, name, rehydrate),
	);
	window.addEventListener("storage", (event) => {
		if (event.key === name) rereading.request();
	});
	subscribeDurableStoreChanged(name, () => rereading.request(), transport);
}
