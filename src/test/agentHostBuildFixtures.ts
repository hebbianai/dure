// What Update agents last read of each agent's Host, set up for a test.
import { useAgentHostBuildStore } from "@/lib/agents/agentHostBuildRead";
import type { AgentHostBuild } from "@/lib/agents/agentUpdate";
import { hmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { Agent } from "@/types";

/** Records that the backend `profileId` last listed `agent`'s Host as
 * running `release` (or as `build`), as Update agents reads it (#2694). */
export function seedAgentHostBuild(
	agent: Pick<Agent, "id" | "runtimeBinding">,
	release: string | AgentHostBuild,
	profileId = "local",
): void {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1") {
		throw new Error("seedAgentHostBuild needs a managed Hmux binding");
	}
	const build: AgentHostBuild =
		typeof release === "string" ? { kind: "running", release } : release;
	useAgentHostBuildStore.setState((state) => {
		const backend = state.backends[profileId];
		return {
			backends: {
				...state.backends,
				[profileId]: {
					agents: {
						...backend?.agents,
						[agent.id]: {
							agentId: agent.id,
							sessionId: binding.sessionId,
							workspaceId: binding.workspaceId,
							...(binding.stopFence
								? { stopFence: hmuxManagedGeneration(binding.stopFence) }
								: {}),
							build,
						},
					},
					readAgain: backend?.readAgain ?? false,
				},
			},
		};
	});
}
