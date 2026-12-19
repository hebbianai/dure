// An Agent's credential moves for a surface that is not its pane: the Work
// detail, or a phone asking the desktop. Each runs the same transition the
// pane's account selector runs, bound to the agent and source fences.
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import {
	applyDeferredCredentialSwitchNow,
	cancelDeferredCredentialSwitch,
} from "@/lib/sessions/credentials/deferredCredentialSwitchRuntime";
import { resolveLegacyAgentPaneTarget } from "@/lib/sessions/managed/managedAgentTarget";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The pane a switch names as its source: the one pane that presents the
 * agent when there is exactly one, otherwise the agent's canonical pane id,
 * which the transition treats as an unmounted presentation. */
function agentSourcePanelId(agent: Agent): string {
	const panes = agentPaneLocations(
		useStore.getState().layouts,
		mountedDockviewEntries(),
	).filter((pane) => pane.agentId === agent.id);
	return panes.length === 1
		? panes[0].panelId
		: resolveLegacyAgentPaneTarget(agent).panelId;
}

function agentById(agentId: string): Agent {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	if (!agent) throw new Error("client_agent_runtime_transition_unavailable");
	return agent;
}

/** Switch, apply or cancel an Agent's account from outside its pane. */
export function agentCredentialPort(agentId: string) {
	return {
		switch: async (
			targetCredentialId: string | null,
			options?: { shareConversations?: true },
		) =>
			requestAgentCredentialTransition({
				agentId,
				targetCredentialId,
				sourcePanelId: agentSourcePanelId(agentById(agentId)),
				...options,
			}),
		applyPending: () => applyDeferredCredentialSwitchNow(agentId),
		cancelPending: async () => cancelDeferredCredentialSwitch(agentId),
	};
}
