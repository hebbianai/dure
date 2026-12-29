import { useStore } from "@/store";

/** Cluster hooks for Work waiting-line views: read saved accounts and SSH hosts
 * without direct component coupling to `@/store`. */
export function useWorkStartQueueAccounts() {
	return useStore((state) => state.accounts);
}

export function useWorkStartQueueSshHosts() {
	return useStore((state) => state.sshHosts);
}
