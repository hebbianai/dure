import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { type AppWriteRequest, followAppWrites } from "@/lib/ipc/appWrites";
import type { Agent } from "@/types";

export function installAppWrites() {
	return followAppWrites((appWrites) => {
		useAgentAttention.setState({ appWrites });
	});
}

/** A remote attachment can share the local agent's ID. Only a terminal
 * on this computer in the original project can show its card. */
export function appWriteFor(agent: Agent, request: AppWriteRequest) {
	return agent.id === request.agentId && agent.projectId === request.projectId &&
		agent.runtimeBinding?.source === "local" && managedBackendProfileId(agent) === "local" &&
		agent.interactionProfile?.kind !== "structured_protocol";
}
