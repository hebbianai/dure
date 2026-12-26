import { useAgentLaunchSelectionView } from "@/components/panels/useAgentLaunchSelectionView";
import { useAgentRuntimeReplacing } from "@/components/work/useAgentRuntimeReplacing";
import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What the launch pills of Work's box, and of the quick message box, are
 * made from: the Agent's own launch settings, with or without a pane of it
 * (#4171), its provider's catalog, and whether its runtime changes now. */
export function useWorkLaunchSelection(agent: Agent, enabled = true) {
	const projects = useStore((state) => state.projects);
	const accounts = useStore((state) => state.accounts);
	const project = projects.find((candidate) => candidate.id === agent.projectId);
	const { launchSelection: launch } = useAgentLaunchSelectionView(
		agent,
		agent.id,
		{
			backendProfileId: agentTargetBackendProfileId(agent, projects),
			enabled,
		},
	);
	const replacing = useAgentRuntimeReplacing(agent);
	return {
		launch: enabled ? launch : undefined,
		project,
		accounts,
		catalogSource: enabled
			? agentProviderCatalogSource(agent, project, accounts)
			: undefined,
		busy: launch.switching || replacing,
	};
}
