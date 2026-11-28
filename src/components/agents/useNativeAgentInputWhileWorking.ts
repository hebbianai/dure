import { agentAcceptsInputWhileWorking } from "@/lib/agents/providerInputWhileWorking";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether the composer may send to this terminal agent while it works: its
 * provider's prompt takes input during a turn and the Host of its session
 * advertises the prompt while working. */
export function useNativeAgentInputWhileWorking(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	const hostCapabilities = useStore((state) =>
		binding?.runtime === "hmux_managed_v1"
			? state.hmuxSessionMetadata[
					hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)
				]?.capabilities
			: undefined,
	);
	return agentAcceptsInputWhileWorking(agent.provider, hostCapabilities);
}
