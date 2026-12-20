// Where the fold of an agent's latest turn shows in its conversation with
// the person (#2967), and the agent it reads, as this app holds them.
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useAgentNow } from "@/components/team/useAgentNow";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { type AgentTurnStepsPlace, turnStepsPlace } from "@/lib/work/agentTurnSteps";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The agent of a direct conversation this app runs, and where its steps
 * show; nothing for a person, an agent elsewhere, or no place. */
export function useWorkAgentSteps(
	listed: TeamListedConversation,
): { agentId: string; place: AgentTurnStepsPlace } | undefined {
	const { snapshot } = useTeamChannels();
	const principal = dmPartner(snapshot, listed.conversation);
	const now = useAgentNow(principal, undefined);
	const agentId = principal?.kind === "agent" ? principal.agentId : undefined;
	const here = useStore((state) => agentId !== undefined && state.agents.some((agent) => agent.id === agentId));
	const place = turnStepsPlace(snapshot.messages.get(listed.key), snapshot.viewer, now?.kind === "responding");
	return agentId !== undefined && here && place ? { agentId, place } : undefined;
}

/** The agent with this id, as the store holds it. */
export function useStoreAgent(agentId: string): Agent | undefined {
	return useStore((state) => state.agents.find((agent) => agent.id === agentId));
}
