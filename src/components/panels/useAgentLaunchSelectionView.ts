import { useCallback, useEffect } from "react";
import { useAgentRuntimeLaunchSelectionHydration } from "@/components/panels/useAgentRuntimeLaunchSelectionHydration";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { agentSourcePanelId } from "@/lib/agents/agentCredentialPort";
import {
	agentLaunchActionIsCurrent,
	dismissAgentLaunchError,
	holdAgentLaunchAction,
	switchAgentLaunchSelection,
	useAgentLaunchActions,
} from "@/lib/agents/agentLaunchActions";
import type {
	AgentRuntimeLaunchExpectation,
	AgentRuntimeLaunchSelectionUpdateV1,
	AgentRuntimeLaunchSelectionView,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import {
	cancelPendingLaunchSelectionChange,
	pendingLaunchSelectionChange,
} from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { recoverStructuredAgentRuntimeProjection } from "@/lib/agents/agentRuntimeTransitionAction";
import { applyDeferredCredentialSwitchNow } from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { useStore } from "@/store";
import type { Agent } from "@/types";

interface AgentLaunchSelectionViewOptions {
	/** The pane that shows the view; a surface that is no pane of the Agent,
	 * such as Work's box, gives none. That one reads a terminal Agent's
	 * settings from its backend where this window has none yet, which a pane
	 * doesn't: a Space mounts many at once. */
	paneId?: string;
	/** The Agent's backend, for a surface that lists Agents of several: two
	 * computers can each have one with the same ID. */
	backendProfileId?: string;
	/** False reads nothing: the surface offers no launch settings. */
	enabled?: boolean;
}

/** An Agent's launch settings (model, effort, permissions) and the one way to
 * change them, by Agent (#4171): its pane and Work's box read the same
 * committed settings, show the same change under way and run every pick
 * through the same action. */
export function useAgentLaunchSelectionView(
	agent: Agent | undefined,
	agentId: string,
	{
		paneId,
		backendProfileId,
		enabled = true,
	}: AgentLaunchSelectionViewOptions,
) {
	const getAgent = useCallback(() => {
		const { agents, projects } = useStore.getState();
		if (backendProfileId === undefined)
			return agents.find((candidate) => candidate.id === agentId);
		const target = resolveBackendAgentTarget(
			agents,
			projects,
			agentId,
			backendProfileId,
		);
		return target.kind === "match" ? target.agent : undefined;
	}, [agentId, backendProfileId]);
	const isCurrentSource = useCallback(
		(
			_agentId: string,
			sourceBackendProfileId: string,
			interactionSessionId: string,
		) => {
			const profile = getAgent()?.interactionProfile;
			return (
				profile?.kind === "structured_protocol" &&
				profile.backendProfileId === sourceBackendProfileId &&
				profile.interactionSessionId === interactionSessionId
			);
		},
		[getAgent],
	);
	const ownerKey = agent ? agentRuntimePresentationOwnerKey(agent) : null;
	const profile = enabled ? agent?.interactionProfile : undefined;
	const { launchState, setLaunchState, retryHydration } =
		useAgentRuntimeLaunchSelectionHydration({
			agentId,
			ownerKey,
			backendProfileId: profile?.backendProfileId,
			interactionSessionId: profile?.interactionSessionId,
			terminalBackendProfileId:
				enabled &&
				paneId === undefined &&
				!agent?.interactionProfile &&
				agent?.runtimeBinding?.runtime === "hmux_managed_v1"
					? backendProfileId
					: undefined,
			getAgent,
			isCurrentSource,
			recoverRuntimeProjection: recoverStructuredAgentRuntimeProjection,
		});
	useEffect(() => holdAgentLaunchAction(agentId), [agentId]);
	const action = useAgentLaunchActions((actions) => actions[agentId]);
	const committed = useStore(
		(state) => state.agentRuntimeLaunchPresentation[agentId],
	);
	const shown = agentLaunchActionIsCurrent(action, ownerKey, committed)
		? action
		: undefined;
	const switchSelection = useCallback(
		(
			update: AgentRuntimeLaunchSelectionUpdateV1,
			expected?: AgentRuntimeLaunchExpectation,
			options?: { readonly inPlace?: boolean },
		) => {
			const current = getAgent();
			return switchAgentLaunchSelection(
				{
					agentId,
					backendProfileId,
					// Without a pane of its own, the Agent's one pane, else the
					// pane it would have.
					panelId: paneId ?? (current ? agentSourcePanelId(current) : agentId),
					getAgent,
				},
				update,
				expected,
				options,
			);
		},
		[agentId, backendProfileId, getAgent, paneId],
	);
	const dismissError = useCallback(
		() => dismissAgentLaunchError(agentId),
		[agentId],
	);
	const pending = pendingLaunchSelectionChange(agent);
	const launchSelection: AgentRuntimeLaunchSelectionView = {
		...(pending
			? {
					pending,
					cancelPending: () =>
						cancelPendingLaunchSelectionChange(agentId, pending.requestId),
					applyPendingNow: () =>
						applyDeferredCredentialSwitchNow(agentId, pending.requestId),
				}
			: {}),
		ownerKey: agent ? agentRuntimePaneActionOwnerKey(agent) : undefined,
		...(paneId === undefined ? {} : { paneId }),
		...(launchState.loaded
			? { selectionRevision: launchState.selectionRevision }
			: {}),
		conversationId: agent ? managedConversationId(agent) : undefined,
		loaded: launchState.loaded,
		hydrationError: launchState.hydrationError,
		model: launchState.model,
		effort: launchState.effort,
		permissionMode: launchState.permissionMode,
		switching: shown?.switching === true,
		...(shown?.switching && shown.inPlace ? { switchingInPlace: true } : {}),
		error: shown?.error?.detail ?? null,
		errorMessage: shown?.error?.message,
		switchSelection,
		retryHydration,
		dismissError,
	};
	return { launchSelection, setLaunchState };
}
