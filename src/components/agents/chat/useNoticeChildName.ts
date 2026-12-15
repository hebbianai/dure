import { useCallback } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import type { AgentNoticePartV1 } from "@/lib/agents/chat/agentConversationTypes";
import { useStore } from "@/store";

/** A child's name in Dure's notice, from this app's own records of its
 * agents; `undefined` for a child this app doesn't list. */
export function useNoticeChildName(): (
	part: AgentNoticePartV1,
) => string | undefined {
	const agents = useStore((state) => state.agents);
	return useCallback(
		(part) => {
			const agent = part.agentId
				? agents.find((candidate) => candidate.id === part.agentId)
				: undefined;
			return agent ? agentDisplayName(agent) : undefined;
		},
		[agents],
	);
}
