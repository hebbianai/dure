import { useCallback } from "react";
import { useAgentRuntimeLaunchSelectionHydration } from "@/components/panels/useAgentRuntimeLaunchSelectionHydration";
import {
	agentLaunchActionIsCurrent,
	dismissAgentLaunchError,
	switchAgentLaunchSelection,
	useAgentLaunchActions,
} from "@/lib/agents/agentLaunchActions";
import { agentLaunchKey } from "@/lib/agents/agentLaunchHolds";
import type {
	AgentRuntimeLaunchExpectation,
	AgentRuntimeLaunchSelectionUpdateV1,
	AgentRuntimeLaunchSelectionView,
	AgentRuntimeLaunchSwitchOptions,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import {
	applyWaitingChangeNow,
	removeFromWaitingChange,
} from "@/lib/agents/agentRuntimeAtRestActions";
import { pendingLaunchSelectionChange } from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { recoverStructuredAgentRuntimeProjection } from "@/lib/agents/agentRuntimeTransitionAction";
import { findTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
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
		if (backendProfileId !== undefined)
			return findTargetAgent({ agentId, backendProfileId });
		return useStore
			.getState()
			.agents.find((candidate) => candidate.id === agentId);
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
	const { launchState, unread, setLaunchState, retryHydration } =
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
	const actionKey = agent ? agentLaunchKey(agent) : agentId;
	const action = useAgentLaunchActions((actions) => actions[actionKey]);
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
			options?: AgentRuntimeLaunchSwitchOptions,
		) => {
			return switchAgentLaunchSelection(
				{ agentId, backendProfileId, getAgent },
				update,
				expected,
				options,
			);
		},
		[agentId, backendProfileId, getAgent],
	);
	const dismissError = useCallback(
		() => dismissAgentLaunchError(actionKey),
		[actionKey],
	);
	// The change its backend keeps for the Agent's rest (#3902), over what
	// the Agent runs with once that is read.
	const pending = pendingLaunchSelectionChange(
		agent,
		launchState.loaded
			? {
					model: launchState.model,
					effort: launchState.effort,
					permissionMode: launchState.permissionMode,
				}
			: undefined,
	);
	const restartWaiting = !pending && agentChangeWaits(agent);
	const waiting = {
		agentId,
		...(backendProfileId === undefined ? {} : { backendProfileId }),
	};
	const launchSelection: AgentRuntimeLaunchSelectionView = {
		...(pending
			? {
					pending,
					cancelPending: () => removeFromWaitingChange(waiting, "settings"),
					applyPendingNow: () => applyWaitingChangeNow(waiting),
				}
			: {}),
		...(restartWaiting ? { restartWaiting: true as const } : {}),
		ownerKey: agent ? agentRuntimePaneActionOwnerKey(agent) : undefined,
		...(paneId === undefined ? {} : { paneId }),
		...(launchState.loaded
			? { selectionRevision: launchState.selectionRevision }
			: {}),
		conversationId: agent ? managedConversationId(agent) : undefined,
		loaded: launchState.loaded,
		hydrationError: launchState.hydrationError,
		...(unread ? { unread: true as const } : {}),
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
