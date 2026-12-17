import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useRunningConversationPeers } from "@/components/sessions/useRunningConversationPeers";
import { conversationContinuationName } from "@/lib/sessions/recovery/conversationContinuationName";
import type { Agent } from "@/types";

/** The running Agent that continues `agent`'s conversation (#1371), with
 * the name a line about it gives it, or undefined while nothing else writes
 * the conversation. Titles come from the one title authority, so the name
 * is the one its row shows. */
export function useConversationContinuation(
	agent: Agent,
): { readonly agentId: string; readonly name: string } | undefined {
	const continuing = useRunningConversationPeers(agent.id)[0];
	const ownTitle = useAgentTitle(agent);
	const continuingTitle = useAgentTitle(continuing);
	return continuing && ownTitle !== undefined && continuingTitle !== undefined
		? {
				agentId: continuing.id,
				name: conversationContinuationName(ownTitle, continuingTitle),
			}
		: undefined;
}
