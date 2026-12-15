// Settings → Backends' store wiring: the rows it shows, from the backends
// the watch reads, this computer's profile catalog and the registered SSH
// Hosts.
import { useEffect, useMemo, useState } from "react";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendCatalog,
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

/** The profile catalog, read when the page opens and again after each pass
 * of the backends watch, which follows every change to it. A read keeps
 * showing the one before it until it answers. */
function useBackendCatalog(pass: unknown): BackendCatalog {
	const [catalog, setCatalog] = useState<BackendCatalog>({ kind: "reading" });
	useEffect(() => {
		void pass;
		let current = true;
		void listDureBackendProfilesIfAny().then(
			(profiles) => {
				if (current) setCatalog({ kind: "read", profiles });
			},
			() => {
				if (current) setCatalog({ kind: "unreadable" });
			},
		);
		return () => {
			current = false;
		};
	}, [pass]);
	return catalog;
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
	const catalog = useBackendCatalog(backends);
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
			backendHostRows(
				backends,
				catalog,
				hosts,
				localProfileId === undefined ? [] : [localProfileId],
			),
		[backends, catalog, hosts, localProfileId],
	);
	/** Whether the rows say every Host's backend: the catalog was read, or
	 * can't be. */
	const settled = catalog.kind !== "reading";
	return { rows, backends, settled, appVersion, connect };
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
