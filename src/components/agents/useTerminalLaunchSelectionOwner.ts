import { useAgentLaunchSelectionOwner } from "@/components/agents/AgentLaunchSelectionControls";
import { agentLoginAccount } from "@/lib/agents/agentAccountChoices";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import type { AccountProfile, Agent, Project } from "@/types";

/** A terminal Agent's launch pills, the same in its pane and in Work's box
 * (#4171). An Agent whose runtime no backend keeps has none. A pick joins
 * the change its backend keeps for the Agent's rest (#3902); only the app's
 * own waiting account switch, for an Agent with no backend switch, holds
 * every pick. */
export function useTerminalLaunchSelectionOwner(
	agent: Agent,
	{
		launch,
		project,
		accounts,
		busy,
	}: {
		launch: AgentRuntimeLaunchSelectionView | undefined;
		project: Project | undefined;
		accounts: readonly AccountProfile[];
		busy: boolean;
	},
): AgentLaunchSelectionSurface | undefined {
	const offered =
		agent.runtimeBinding?.runtime === "hmux_managed_v1" ? launch : undefined;
	return useAgentLaunchSelectionOwner({
		provider: agent.provider,
		runtime: "terminal",
		launch: offered,
		catalogSource: offered
			? agentProviderCatalogSource(agent, project, accounts)
			: undefined,
		busy: busy || agentWaitingChange(agent)?.owner === "app",
		account: agentLoginAccount(agent, project, accounts),
	});
}
