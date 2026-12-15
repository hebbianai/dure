// Settings → Backends' store wiring: the rows it shows, from the backends
// the watch reads and the registered SSH Hosts.
import { useMemo } from "react";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	backendHostRows,
	hostsCanHaveBackends,
} from "@/lib/platform/backendHostRows";
import { openTerminalPanel } from "@/lib/workspace/dock/terminalOpen";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const NO_HOSTS: never[] = [];

/** The registered SSH Hosts this app can set a backend up on. */
function useBackendHosts() {
	return useStore((state) =>
		hostsCanHaveBackends() ? state.sshHosts : NO_HOSTS,
	);
}

export function useBackendsPageState() {
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const localProfileId = useBackendCompatibilityStore(
		(state) => state.localBackend?.profileId,
	);
	const appVersion = useBackendCompatibilityStore(
		(state) => state.compatibility?.backend?.packageVersion,
	);
	const hosts = useBackendHosts();
	const activeDesktopId = useStore((state) => state.activeDesktopId);
	/** Opens a terminal on `host`, which connects to it, so its key can be
	 * accepted. */
	const connect = (host: SshHostConfig) =>
		void openTerminalPanel(activeDesktopId, {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
		});
	const rows = useMemo(
		() =>
			backendHostRows(backends, hosts, [
				...backends.map((backend) => backend.profileId),
				...(localProfileId === undefined ? [] : [localProfileId]),
			]),
		[backends, hosts, localProfileId],
	);
	return { rows, appVersion, connect };
}

/** Whether Settings lists Backends: while a backend is configured, or a Host
 * could have one set up. */
export function useBackendsPageShown(): boolean {
	const backends = useBackendCompatibilityStore(
		(state) => state.backends.length > 0,
	);
	const hosts = useBackendHosts().length > 0;
	return backends || hosts;
}
