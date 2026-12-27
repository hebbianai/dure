import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";

/** Since when the Agent of this Chat rests (#3928), if it does. */
export function useChatRestingSince({ page }: Pick<AgentChatSessionView, "page">): number | undefined {
	const agentId = page?.binding.agentId;
	return useAgentAttention((state) => (agentId === undefined ? undefined : state.restingSince[agentId]));
}
