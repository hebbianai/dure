import {
	type AgentInputWhileWorking,
	agentInputWhileWorking,
} from "@/lib/agents/providerInputWhileWorking";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether the composer may send to this terminal agent while it works, by
 * its provider's prompt and the capabilities the Host of its session
 * advertises. */
export function useNativeAgentInputWhileWorking(
	agent: Agent,
): AgentInputWhileWorking {
	const binding = agent.runtimeBinding;
	const hostCapabilities = useStore((state) =>
		binding?.runtime === "hmux_managed_v1"
			? state.hmuxSessionMetadata[
					hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)
				]?.capabilities
			: undefined,
	);
	return agentInputWhileWorking(agent.provider, hostCapabilities);
}
