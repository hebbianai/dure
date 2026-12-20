import { useMemo } from "react";
import { useAgentLaunchSelectionOwner } from "@/components/agents/AgentLaunchSelectionControls";
import { useObservedTurnSettings } from "@/components/agents/chat/useObservedTurnSettings";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	observedProviderCatalog,
	observedSessionInit,
} from "@/lib/agents/chat/observedRuntimeFacts";
import { PROVIDER_IDS } from "@/lib/agents/providers";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";

/** A Chat Agent's launch pills, owned by its pane (#2718): the pane stays
 * mounted while its large window or the Work view shows the conversation,
 * which follow the pills it publishes. What the runtime reported (its model,
 * catalog and turn settings) comes from the session's timeline, and a turn
 * that runs or is being sent holds the picks it can't take. */
export function useChatLaunchSelectionOwner(
	session: AgentChatSessionView,
	{
		launch,
		catalogSource,
		busy,
	}: {
		launch: AgentRuntimeLaunchSelectionView;
		catalogSource?: ProviderCatalogSource;
		busy: boolean;
	},
): AgentLaunchSelectionSurface | undefined {
	const rows = session.page?.rows;
	const binding = session.page?.binding;
	const observed = useMemo(() => {
		const page = rows ? { rows } : undefined;
		return {
			model: observedSessionInit(page).model,
			catalog: observedProviderCatalog(page),
		};
	}, [rows]);
	const turnSettings = useObservedTurnSettings(
		rows,
		binding
			? `${binding.interactionSessionId}:${binding.runtime.runtimeGeneration}:${binding.runtime.providerEpoch}`
			: null,
	);
	const provider = binding
		? (PROVIDER_IDS.find((candidate) => candidate === binding.providerId) ??
			null)
		: null;
	// Until the session names a provider Dure knows, there are no pills, and
	// the provider passed stands for none.
	return useAgentLaunchSelectionOwner({
		provider: provider ?? PROVIDER_IDS[0],
		runtime: "chat",
		launch: provider ? launch : undefined,
		observedModel: observed.model,
		catalog: observed.catalog,
		catalogSource,
		busy,
		turnRunning: session.sending || Boolean(session.activeTurn),
		turnSettings,
	});
}
