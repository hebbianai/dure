import type { SshHostConfig } from "@/types";
import { useStore } from "@/store";

/** Store subscriptions for Settings → Servers' SSH hosts section. */
export function useSshHostsSectionState() {
	const sshHosts = useStore((state) => state.sshHosts);
	const activeDesktopId = useStore((state) => state.activeDesktopId);
	return { sshHosts, activeDesktopId };
}

/** `host` as it is saved now, or as it was once it is gone. */
export const useCurrentSshHost = (host: SshHostConfig): SshHostConfig =>
  useStore((state) => state.sshHosts.find(({ id }) => id === host.id)) ?? host;
