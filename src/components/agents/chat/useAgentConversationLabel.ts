import { useMemo } from "react";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import type { AgentTimelineSettledPageV1 } from "@/lib/agents/chat/agentConversationContract";
import { formatConversationContextLabel } from "@/lib/agents/chat/contextUsage";
import { observedConversationTitle } from "@/lib/agents/chat/observedRuntimeFacts";
import { useStore } from "@/store";

/** Identifies which conversation a composer indicator describes, combining the
 * agent's Dure name with the provider-reported conversation title when known. */
export function useAgentConversationLabel(
	agentId: string,
	rows?: AgentTimelineSettledPageV1["rows"],
): string | null {
	const agentName = useStore((state) => {
		const agent = state.agents.find((candidate) => candidate.id === agentId);
		return agent ? agentDisplayName(agent) : undefined;
	});
	const title = useMemo(
		() => observedConversationTitle(rows ? { rows } : undefined),
		[rows],
	);
	return useMemo(
		() => formatConversationContextLabel(agentName, title),
		[agentName, title],
	);
}
