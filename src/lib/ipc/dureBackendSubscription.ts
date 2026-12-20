import type { DureBackendInvoke } from "./dureBackend";
import { pageWork } from "@/lib/workspace/performance/pageWork";

/** A successfully opened channel stops delivering locally on the first
 * close, even if the backend is no longer reachable. */
export function activeBackendSubscription(
	invokeCommand: DureBackendInvoke,
	subscriptionId: string,
) {
	pageWork.current.backendSubscriptions++;
	let closed = false;
	return {
		get closed() {
			return closed;
		},
		async close() {
			if (closed) return;
			closed = true;
			pageWork.current.backendSubscriptions--;
			await invokeCommand("dure_backend_unsubscribe", { subscriptionId });
		},
	};
}
