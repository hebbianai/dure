// An Agent's credential moves for a surface that is not its pane: the Work
// detail, or a phone asking the desktop. Each runs the same transition the
// pane's account selector runs, bound to the agent and source fences.
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import { resolveTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import {
	applyWaitingChangeNow,
	removeFromWaitingChange,
} from "@/lib/agents/agentRuntimeAtRestActions";
import { resolveLegacyAgentPaneTarget } from "@/lib/sessions/managed/managedAgentTarget";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

/** The pane a switch names as its source: the one pane that presents the
 * agent when there is exactly one, otherwise the agent's canonical pane id,
 * which the transition treats as an unmounted presentation. */
function agentSourcePanelId(agent: Agent): string {
	// Only the app-owned switch asks for a pane. It and the pane both
	// address agents by ID alone, so neither can safely use a shared ID.
	resolveTargetAgent(agent.id);
	const panes = agentPaneLocations(
		useStore.getState().layouts,
		mountedDockviewEntries(),
	).filter((pane) => pane.agentId === agent.id);
	return panes.length === 1
		? panes[0].panelId
		: resolveLegacyAgentPaneTarget(agent).panelId;
}

/** Switch, apply or cancel an Agent's account from outside its pane. */
export function agentCredentialPort(agentId: string, backendProfileId?: string) {
	const target = {
		agentId,
		...(backendProfileId !== undefined && { backendProfileId }),
	};
	return {
		switch: async (
			targetCredentialId: string | null,
			options?: {
				shareConversations?: true;
				projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
				stopAtRevision?: number;
				keepCurrentLogin?: true;
				/** Another provider the agent goes on with, on its login
				 * `targetCredentialId` (#2857). */
				targetProviderId?: Provider;
				/** That move waits until the agent's turn ends. */
				whenIdle?: true;
			},
		) =>
			requestAgentCredentialTransition({
				agentId,
				backendProfileId,
				targetCredentialId,
				sourcePanelId: agentSourcePanelId,
				...options,
			}),
		// The switch that waits applies with whatever else waits, and is taken
		// out alone.
		applyPending: () => applyWaitingChangeNow(target),
		cancelPending: () => removeFromWaitingChange(target, "account"),
	};
}
