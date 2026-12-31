import { useEffect, useMemo, useState } from "react";
import { readLaunchCatalogs, type LaunchCatalog } from "@/lib/agents/launchCatalogs";
import { ACTIVE_PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { isCheckedProvider } from "@/lib/usage/accountUsageProfiles";
import { useStore } from "@/store";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { Provider } from "@/types";

// The host can answer for a service before any of its accounts have loaded.
// Local installation and usage filters say nothing about a different host.
export const expectedProviders = ACTIVE_PROVIDER_IDS.filter(isCheckedProvider);
const empty: LaunchCatalog[] = [];

export function useLaunchCatalogs(authority: DureBackendRouteAuthorityV1 | undefined, retry: number) {
	const accounts = useStore((state) => state.accounts);
	const local = authority?.target.source === "local" ? accounts : undefined;
	const [result, update] = useState<{
		authority: DureBackendRouteAuthorityV1; retry: number; accounts: typeof local;
		batches: Partial<Record<Provider, LaunchCatalog[]>>;
	}>();
	useEffect(() => {
		if (!authority) { update(undefined); return; }
		let active = true;
		const batches: Partial<Record<Provider, LaunchCatalog[]>> = {};
		for (const provider of expectedProviders) {
			void readLaunchCatalogs(authority, provider, local ?? []).catch((): LaunchCatalog[] => [{
				provider, accountName: "", read: {
					login: { providerId: provider, routeAuthority: authority, referenceId: null, credentialGeneration: null, current: true },
					result: { state: "failed" },
				},
			}]).then((entries) => {
				if (!active) return;
				batches[provider] = entries;
				update({ authority, retry, accounts: local, batches: { ...batches } });
			});
		}
		return () => { active = false; };
	}, [authority, local, retry]);
	return useMemo(() => result && result.authority === authority && result.retry === retry && result.accounts === local
		? expectedProviders.flatMap((id) => result.batches[id] ?? []) : empty, [authority, result, retry, local]);
}
