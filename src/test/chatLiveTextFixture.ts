import type { AgentChatLiveText } from "@/lib/agents/chat/agentChatSessionView";

/** A session's live text that does not change. */
export function heldLiveText(
	text: ReturnType<AgentChatLiveText["read"]> = [],
): AgentChatLiveText {
	return { subscribe: () => () => {}, read: () => text };
}
