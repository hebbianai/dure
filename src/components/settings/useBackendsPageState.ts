// Settings → Backends' store wiring: the rows it shows, from the backends
// the watch reads, this computer's profile catalog and the registered SSH
// Hosts.
import { useEffect, useMemo, useState } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import {
	hostRunKey,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendCatalog,
	backendHostRows,
	hostsCanHaveBackends,
} from "@/lib/platform/backendHostRows";
import { useBackendRemovalStore } from "@/lib/platform/backendRemoval";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";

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
	const runs = useBackendActionStore((state) => state.runs);
	const rows = useMemo(
		() =>
			backendHostRows(
				backends,
				catalog,
				hosts,
				localProfileId === undefined ? [] : [localProfileId],
				(hostId) => {
					const phase = runs[hostRunKey(hostId)]?.phase;
					return phase === "running" || phase === "done";
				},
			),
		[backends, catalog, hosts, localProfileId, runs],
	);
	/** Whether the rows say every Host's backend: the catalog was read, or
	 * can't be. */
	const settled = catalog.kind !== "reading";
	return { rows, backends, settled, appVersion };
}

/** What this app calls an agent, by its session. */
export function useAgentNameBySession() {
	const agents = useStore((state) => state.agents);
	return (sessionId: string): string | undefined => {
		const agent = agents.find((candidate) => candidate.sessionId === sessionId);
		return agent && agentDisplayName(agent);
	};
}

/** Whether Settings lists Backends: while a backend is configured, a Host
 * could have one set up, an older backend is in this computer's way, or a
 * removal has just taken the last one and says what stays on its server. */
export function useBackendsPageShown(): boolean {
	const backends = useBackendCompatibilityStore(
		(state) => state.backends.length > 0,
	);
	const hosts = useBackendHosts().length > 0;
	const previous = usePreviousBackendStore(
		(state) => state.shown.backend !== null || state.shown.updatingData,
	);
	const removed = useBackendRemovalStore((state) =>
		Object.values(state.runs).some(({ phase }) => phase === "done"),
	);
	return backends || hosts || previous || removed;
}
