import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { type AppWriteRequest, followAppWrites } from "@/lib/ipc/appWrites";
import type { Agent } from "@/types";

export function installAppWrites() {
	return followAppWrites((appWrites) => {
		useAgentAttention.setState({ appWrites });
	});
}

/** IDE and registered project IDs are different namespaces. Match the
 * local terminal the desktop verified, including its original workspace. */
export function appWriteFor(agent: Agent, request: AppWriteRequest) {
	const binding = agent.runtimeBinding;
	return agent.id === request.agentId && binding?.source === "local" && managedBackendProfileId(agent) === "local" &&
		binding.sessionId === request.sessionId && binding.workspaceId === request.workspaceId &&
		agent.interactionProfile?.kind !== "structured_protocol";
}
