// Settings → Backends' store wiring: the rows it shows, from the backends
// the watch reads, this computer's profile catalog and the registered SSH
// Hosts.
import { useEffect, useMemo, useState } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { currentHubAlertRules } from "@/lib/hub/alertRules";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { hubDevices, type PairedDevice } from "@/lib/ipc/system";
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
import { commandMessagesEnabled } from "@/lib/settings/notifyPrefs";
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

/** Only this computer's list is read when the page opens. */
function useCommandMessagePhones(): readonly PairedDevice[] {
	const enabled = useStore(() => currentHubAlertRules().agentMessages);
	const [phones, setPhones] = useState<PairedDevice[]>([]);
	useEffect(() => {
		if (!enabled) return;
		let current = true;
		void hubDevices().catch(() => []).then((devices) => {
			if (current) setPhones(devices ?? []);
		});
		return () => {
			current = false;
		};
	}, [enabled]);
	return enabled ? phones : [];
}

/** One switch for all `profiles` of a backend. Saving it also drops the IDs of
 * profiles this computer no longer has (`known`), so that a server added later
 * under such an ID starts switched on. */
export function useBackendCommandMessages(
	profiles: ReadonlySet<string>,
	known: readonly { readonly id: string }[],
) {
	const enabled = useStore((state) => commandMessagesEnabled(state.notifyPrefs, profiles));
	const setEnabled = (on: boolean) => {
		const { notifyPrefs, setNotifyPrefs } = useStore.getState();
		const others = notifyPrefs.commandMessagesOff.filter(
			(id) => !profiles.has(id) && known.some((profile) => profile.id === id),
		);
		setNotifyPrefs({ commandMessagesOff: on ? others : [...others, ...profiles] });
	};
	return { enabled, setEnabled };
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
	const phones = useCommandMessagePhones();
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
	return { rows, backends, catalog, phones, settled, appVersion };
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
