import {
	convergeDurableRecord,
	createFieldwiseDurableStateConvergence,
	DURABLE_FIELD_MISSING,
	type DurableFieldValue,
} from "@/lib/persistence/durableWriteCoordinator";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { publishDurableStoreChanged } from "@/lib/workspace/window/durableStoreBroadcast";

/**
 * Where a map of hidden panes is saved. Every window hides panes and brings
 * them back, so each pane has a key of its own and what two windows changed is
 * merged key by key. The merge goes by what the records say (`read`), not by
 * the order their fields were written in, and each save is told to the other
 * windows.
 */
export function createHiddenPaneStorage<R>(
	read: (hidden: unknown) => Record<string, R>,
) {
	type Saved = { hidden: Record<string, R> };
	const said = (hidden: DurableFieldValue<Saved["hidden"]>) =>
		hidden === DURABLE_FIELD_MISSING ? hidden : read(hidden);
	return createReferenceAwareLocalStorage<Saved>({
		convergeState: createFieldwiseDurableStateConvergence<Saved>({
			hidden: (base, local, remote) =>
				convergeDurableRecord(said(base), said(local), said(remote)),
		}),
		onCommitted: (name) => void publishDurableStoreChanged(name),
	});
}
