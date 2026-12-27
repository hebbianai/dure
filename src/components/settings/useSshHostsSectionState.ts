import { useStore } from "@/store";

/** Store subscriptions for Settings → Servers' SSH hosts section. */
export function useSshHostsSectionState() {
	const sshHosts = useStore((state) => state.sshHosts);
	const activeDesktopId = useStore((state) => state.activeDesktopId);
	return { sshHosts, activeDesktopId };
}
