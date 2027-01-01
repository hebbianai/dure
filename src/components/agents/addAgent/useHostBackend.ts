import { useCallback, useEffect, useMemo, useState } from "react";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	type DureBackendProfileSummary,
	listDureBackendProfilesIfAny,
	resolveSshHostDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendProfiles";
import {
	type BackendActionRun,
	hostRunKey,
	shownBackendAction,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendCatalog,
	type BackendHostRow,
	backendHostRows,
} from "@/lib/platform/backendHostRows";
import { useStore } from "@/store";

/** The backend that runs the agents started on the chosen machine. */
export interface HostBackend {
	/** Whether the answer is there: always for this computer (`null`). */
	readonly known: boolean;
	retry(): void;
	/** Always on this computer (`null`), and on an SSH Host that has one. A
	 * Host whose backend can't be used counts too, since its agents never
	 * start outside it. False until the answer is there. */
	readonly runs: boolean;
	/** An SSH Host's backend profile, when the Host has one that answers:
	 * new agents there start on its own logins (#1432). */
	readonly profileId?: string;
	/** From the same catalog that resolved this route. */
	readonly profile?: DureBackendProfileSummary;
	readonly row?: BackendHostRow;
	readonly run?: BackendActionRun;
}

export function useHostBackend(hostId: string | null): HostBackend {
	const hosts = useStore((state) => state.sshHosts);
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const local = useBackendCompatibilityStore(
		(state) => state.localBackend?.profileId,
	);
	const runs = useBackendActionStore((state) => state.runs);
	const run =
		hostId === null
			? undefined
			: shownBackendAction(undefined, runs[hostRunKey(hostId)]);
	const selection = useMemo(() => ({ hostId, hosts }), [hostId, hosts]);
	const [request, setRequest] = useState(0);
	const retry = useCallback(() => setRequest((value) => value + 1), []);
	const [answer, setAnswer] = useState<{
		selection: typeof selection;
		run?: BackendActionRun;
		catalog: BackendCatalog;
		runs: boolean;
		profileId?: string;
	}>();
	useEffect(() => {
		if (hostId === null) return;
		let disposed = false;
		// The route and the setup offer must describe the same catalog read.
		// A rejected route alone cannot distinguish a moved Host from an offline one.
		void (async () => {
			let catalog: BackendCatalog = { kind: "unreadable" };
			try {
				const profiles = await listDureBackendProfilesIfAny();
				if (disposed) return;
				catalog = { kind: "read", profiles };
				const route = await resolveSshHostDureBackendRouteAuthority(
					hostId,
					hosts,
					{
						profiles: async () => profiles,
						resolve: resolveSelectedDureBackendRouteAuthority,
					},
				);
				if (!disposed)
					setAnswer({
						selection,
						run,
						catalog,
						runs: !!route,
						profileId: route?.profileId,
					});
			} catch {
				if (!disposed) setAnswer({ selection, run, catalog, runs: true });
			}
		})();
		return () => {
			disposed = true;
		};
	}, [selection, request, backends]);
	const row = useMemo(() => {
		// An edited Host keeps its row while the catalog is read again.
		if (answer?.selection.hostId !== hostId) return;
		return backendHostRows(
			backends,
			answer.catalog,
			hosts,
			local === undefined ? [] : [local],
			(id) => {
				const phase = runs[hostRunKey(id)]?.phase;
				return phase === "running" || phase === "done";
			},
		).find((candidate) => candidate.host?.id === hostId);
	}, [answer, hostId, backends, hosts, local, runs]);
	if (hostId === null) return { known: true, runs: true, retry };
	// Even a readable profile from before setup may point to the old backend.
	if (
		answer?.selection !== selection ||
		(run?.phase === "done" && answer.run !== run)
	)
		return { known: false, runs: false, retry, row, run };
	return {
		known: true,
		runs: answer.runs,
		profileId: answer.profileId,
		profile: answer.catalog.kind === "read"
			? answer.catalog.profiles.find((entry) => entry.id === answer.profileId)
			: undefined,
		retry,
		row,
		run,
	};
}
