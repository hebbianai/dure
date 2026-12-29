import { useStore } from "@/store";

/** Cluster hook for WorkWaitingQueueDetail: reads saved accounts without
 * direct component coupling to `@/store`. */
export function useWorkStartQueueAccounts() {
	return useStore((state) => state.accounts);
}
