import { useMemo, useState } from "react";
import { useAgentLaunchSelectionOwner } from "@/components/agents/AgentLaunchSelectionControls";
import { useAgentChatDraftMoving } from "@/components/agents/chat/useAgentChatDraft";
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

/** What a Chat pane's launch selection gives its composer. */
export interface ChatPaneComposerLaunch {
	/** A switch replaces the runtime: the composer waits for it. */
	readonly replacing: boolean;
	/** The composer says when a send of its own is on its way, such as while
	 * its files upload, before the session sends it. */
	readonly onSubmittingChange: (submitting: boolean) => void;
}

/** A Chat Agent's launch pills, owned by its pane (#2718): the pane stays
 * mounted while its large window or the Work view shows the conversation,
 * which follow the pills it publishes. What the runtime reported (its model,
 * catalog and turn settings) comes from the session's timeline. A switch or
 * a move of the draft holds every pick, and a turn that runs or is being
 * sent, here or in the pane's composer, holds the picks it can't take. */
export function useChatLaunchSelectionOwner(
	session: AgentChatSessionView,
	{
		agentId,
		launch,
		catalogSource,
		busy,
	}: {
		/** The pane's Agent, whose draft a move between windows holds. */
		agentId: string;
		launch: AgentRuntimeLaunchSelectionView;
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
	const launchSelection = useAgentLaunchSelectionOwner({
		provider: provider ?? PROVIDER_IDS[0],
		runtime: "chat",
		launch: provider ? launch : undefined,
		observedModel: observed.model,
		catalog: observed.catalog,
		catalogSource,
		busy: busy || launch.switching || draftMoving,
		turnRunning: submitting || session.sending || Boolean(session.activeTurn),
		turnSettings,
	});
	const replacing = launch.switching && launch.switchingInPlace !== true;
	const composer = useMemo(
		() => ({ replacing, onSubmittingChange: setSubmitting }),
		[replacing],
	);
	return { launchSelection, composer };
}
