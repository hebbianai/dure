import { useMemo } from "react";
import {
	type BackendProviderRecoverySummary,
	liveAgentsByLogin,
	recoveryProviders,
	summarizeBackendRecovery,
} from "@/lib/agents/accountRecoveryOverview";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useBackendLoginRegistries } from "@/lib/agents/backendLoginRegistry";
import { useStore } from "@/store";
import type { Provider } from "@/types";

/** Reads lightweight per-provider automatic recovery status and live agent
 * counts for one backend row in Settings → Servers. */
export function useBackendRecoverySummary(
	profileId: string,
	active: boolean,
): {
	readonly items: readonly BackendProviderRecoverySummary[];
	readonly priorityProvider: Provider | undefined;
} {
	const providers = useMemo(() => recoveryProviders(), []);
	const agents = useStore((state) => state.agents);
	const agentActivity = useStore((state) => state.agentActivity);
	const displayStates = useAgentAttention((state) => state.displayStates);
	const { registries } = useBackendLoginRegistries(
		profileId,
		active ? providers : [],
		{ open: active, observe: false },
	);

	return useMemo(() => {
		if (!active) return { items: [], priorityProvider: undefined };
		const policies = new Map(
			providers.map((provider) => [
				provider,
				registries.get(provider)?.policy ?? null,
			]),
		);
		const registeredCounts = new Map(
			providers.map((provider) => [
				provider,
				new Set(
					(registries.get(provider)?.profiles ?? []).map(
						(entry) => entry.credentialGeneration,
					),
				).size,
			]),
		);
		const liveCounts = new Map(
			providers.map((provider) => [
				provider,
				liveAgentsByLogin({
					agents,
					displayStates,
					agentActivity,
					backendProfileId: profileId,
					provider,
					choiceOf: (id) => id,
				}).totalLive,
			]),
		);
		const all = summarizeBackendRecovery({
			providers,
			policies,
			registeredCounts,
			liveCounts,
		});
		const items = all.filter(
			(item) =>
				item.enabled ||
				item.allowedCount > 0 ||
				item.registeredCount > 0 ||
				item.liveAgentCount > 0,
		);
		const priorityProvider =
			items.find((item) => item.unprotected)?.provider ??
			items.find((item) => item.liveAgentCount > 0)?.provider ??
			items[0]?.provider;
		return { items, priorityProvider };
	}, [active, agents, agentActivity, displayStates, profileId, providers, registries]);
}
