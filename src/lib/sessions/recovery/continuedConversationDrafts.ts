import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What a person had typed or attached and not sent belongs to the
 * conversation: it moves to the composer of the Agent that continues it, still
 * unsent. Drafts live in each window's memory, so each window moves its own. */
export function carryUnsentToContinuation(
	endedAgentId: string,
	next: Agent,
): void {
	const state = useStore.getState();
	if (!state.chatDrafts[endedAgentId]) return;
	state.handOverChatDrafts(endedAgentId, nativeAgentChatDraftIdentity(next));
}
