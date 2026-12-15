import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import { closeRemotePortForwardsOf } from "@/lib/ipc/remotePorts";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

/** The Hosts whose forwards close when the Host list goes from `previous` to
 *  `current`: those removed, and those that now lead elsewhere (another
 *  address, account, credential or route). A rename keeps them. */
export function hostsLosingForwards(
	previous: readonly SshHostConfig[],
	current: readonly SshHostConfig[],
): string[] {
	const now = new Map(current.map((host) => [host.id, host]));
	return previous
		.filter((host) => !sameSshHostOperationalIdentity(now.get(host.id), host))
		.map((host) => host.id);
}

/** A forward dials its Host as it was when the forward opened, so it closes
 *  once the Host is removed or leads elsewhere, whichever writer changed the
 *  list. Closing is idempotent, so every window may watch. */
export function startRemotePortForwardLifecycle(): () => void {
	return useStore.subscribe((state, previous) => {
		if (state.sshHosts === previous.sshHosts) return;
		for (const hostId of hostsLosingForwards(
			previous.sshHosts,
			state.sshHosts,
		)) {
			void closeRemotePortForwardsOf(hostId).catch((error) =>
				console.error("[remote port forwards]", error),
			);
		}
	});
}
