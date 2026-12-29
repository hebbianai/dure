import { useMemo, useState } from "react";
import { useAgentLaunchSelectionOwner } from "@/components/agents/AgentLaunchSelectionControls";
import { useAgentChatDraftMoving } from "@/components/agents/chat/useAgentChatDraft";
import {
	useKeptObservation,
	useObservedTurnSettings,
} from "@/components/agents/chat/useObservedTurnSettings";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	observedProviderCatalog,
	observedSessionInit,
} from "@/lib/agents/chat/observedRuntimeFacts";
import { ACTIVE_PROVIDER_IDS } from "@/lib/agents/providers";
import type { ObservedProviderModelV1 } from "@/lib/agents/providerModels";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";

/** What a Chat Agent's launch selection gives the composer beside it. */
export interface ChatPaneComposerLaunch {
	/** A switch replaces the runtime: the composer waits for it. */
	readonly replacing: boolean;
	/** The composer says when a send of its own is on its way, such as while
	 * its files upload, before the session sends it. */
	readonly onSubmittingChange: (submitting: boolean) => void;
}

/** A Chat Agent's launch pills, made by its pane and by Work's box from the
 * Agent's one launch selection (#4171). The pane stays mounted while its
 * large window shows the conversation, which follows the pills it publishes
 * (#2718). What the runtime reported (its model,
 * catalog and turn settings) comes from the session's timeline. A switch or
 * a move of the draft holds every pick, and a turn that runs or is being
 * sent, here or in the composer beside, holds the picks it can't take. */
export function useChatLaunchSelectionOwner(
	session: AgentChatSessionView,
	{
		agentId,
		launch,
		catalogSource,
		busy,
	}: {
		/** The Agent, whose draft a move between windows holds. */
		agentId: string;
		/** None offers no pills, as for a cloud conversation. */
		launch: AgentRuntimeLaunchSelectionView | undefined;
		catalogSource?: ProviderCatalogSource;
		busy: boolean;
	},
): {
	launchSelection: AgentLaunchSelectionSurface | undefined;
	composer: ChatPaneComposerLaunch;
} {
	const [submitting, setSubmitting] = useState(false);
	const draftMoving = useAgentChatDraftMoving(agentId);
	const rows = session.page?.rows;
	const binding = session.page?.binding;
	const runtimeKey = binding
		? `${binding.interactionSessionId}:${binding.runtime.runtimeGeneration}:${binding.runtime.providerEpoch}`
		: null;
	const observedModel = useMemo(
		() => observedSessionInit(rows ? { rows } : undefined).model,
		[rows],
	);
	const observedCatalog =
		useKeptObservation<readonly ObservedProviderModelV1[] | null>(
			runtimeKey,
			[rows],
			(previous) => {
				const current = observedProviderCatalog(rows ? { rows } : undefined);
				return current ?? previous;
			},
		) ?? null;
	const turnSettings = useObservedTurnSettings(rows, runtimeKey);
	const provider = binding
		? (ACTIVE_PROVIDER_IDS.find((candidate) => candidate === binding.providerId) ??
			null)
		: null;
	// Until the session names a provider Dure knows, there are no pills, and
	// the provider passed stands for none.
	const launchSelection = useAgentLaunchSelectionOwner({
		provider: provider ?? ACTIVE_PROVIDER_IDS[0],
		runtime: "chat",
		launch: provider ? launch : undefined,
		observedModel,
		catalog: observedCatalog,
		catalogSource,
		busy: busy || launch?.switching === true || draftMoving,
		turnRunning: submitting || session.sending || Boolean(session.activeTurn),
		turnSettings,
	});
	const replacing =
		launch?.switching === true && launch.switchingInPlace !== true;
	const composer = useMemo(
		() => ({ replacing, onSubmittingChange: setSubmitting }),
		[replacing],
	);
	return { launchSelection, composer };
}
