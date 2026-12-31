import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId, managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { type AppWriteRequest, followAppWrites } from "@/lib/ipc/appWrites";
import type { Agent } from "@/types";

export function installAppWrites() {
	return followAppWrites((appWrites) => {
		useAgentAttention.setState({ appWrites });
	});
}

/** IDE and registered project IDs are different namespaces. Match the
 * terminal and backend, including the original workspace.
 * Finished automatic calls stay with the local agent across restarts. */
export function appWriteFor(agent: Agent, request: AppWriteRequest) {
	if (agent.id !== request.agentId) return false;
	if (request.remote) {
		const binding = agent.runtimeBinding;
		return binding?.runtime === "hmux_managed_v1" && managedBackendProfileId(agent) === request.remote.profile &&
			binding.sessionId === request.sessionId && binding.workspaceId === request.workspaceId &&
			agent.interactionProfile?.kind !== "structured_protocol";
	}
	if (agent.runtimeBinding?.source === "ssh") return false;
	if (request.ruleId && request.answeredMs !== null && request.status !== "waiting")
		return agentManagerBackendProfileId(agent) === "local";
	const binding = agent.runtimeBinding;
	return binding?.source === "local" && managedBackendProfileId(agent) === "local" &&
		binding.sessionId === request.sessionId && binding.workspaceId === request.workspaceId &&
		agent.interactionProfile?.kind !== "structured_protocol";
}
