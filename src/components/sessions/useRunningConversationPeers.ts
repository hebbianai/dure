import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The other running Agents of `agents` that hold this Agent's conversation.
 * Registrations are compared only when `agents` changes; the more frequent
 * runtime observations filter that result, which is almost always empty. */
export function useRunningConversationPeers(
	agents: readonly Agent[],
	agentId: string | undefined,
): readonly Agent[] {
	const peers = useMemo(
		() => (agentId ? conversationRegistrationPeers(agents, agentId) : []),
		[agents, agentId],
	);
	return useStore(useShallow((state) => runningConversationPeers(peers, state)));
}
