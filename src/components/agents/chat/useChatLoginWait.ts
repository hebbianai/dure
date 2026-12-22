import type { AgentChatDraftIdentity } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { type ChatLoginWait, chatLoginWait } from "@/lib/agents/chat/chatLoginWait";
import { useStore } from "@/store";

export function useChatLoginWait(
	identity: Pick<
		AgentChatDraftIdentity,
		"agentId" | "backendProfileId" | "interactionSessionId"
	>,
): ChatLoginWait | undefined {
	const activity = useStore(
		(state) =>
			state.structuredAgentRuntimeTiers[identity.backendProfileId]?.[
				identity.agentId
			],
	);
	return chatLoginWait(activity, identity.interactionSessionId);
}
