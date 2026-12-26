import { DurableRehydrationCoordinator } from "@/lib/persistence/durableRehydrationCoordinator";
import {
	type DurableStoreBroadcastBackend,
	subscribeDurableStoreChanged,
} from "@/lib/workspace/window/durableStoreBroadcast";

/**
 * Reads a persisted store again whenever another window saves under `name`,
 * from now until `stop`. The browser's storage event and the app's own notice
 * (`publishDurableStoreChanged`, sent by the storage's `onCommitted`) both ask
 * for it, since WebViews are not always given the first. The notice carries no
 * state and is asked for before the first read, so no save falls between the
 * two. Saves that come close together share one read; `request` asks for one.
 */
export function followDurableStore(
	name: string,
	reread: () => Promise<void>,
	transport?: DurableStoreBroadcastBackend,
): { request(): void; stop(): void } {
	const rereading = new DurableRehydrationCoordinator(reread);
	const request = () => rereading.request();
	const onStorage = (event: StorageEvent) => {
		if (event.key === name) request();
	};
	window.addEventListener("storage", onStorage);
	const stopNotice = subscribeDurableStoreChanged(name, request, transport);
	return {
		request,
		stop: () => {
			window.removeEventListener("storage", onStorage);
			stopNotice();
			rereading.dispose();
		},
	};
}
