// This computer's agents for the personal workspace (#2651), as the app
// holds them: the one place the team components read them from the store.
import { useMemo } from "react";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { type LocalAgent, liveState, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
import type { TeamAgentLiveState, TeamPrincipal } from "@/lib/team/teamModel";
import { useStore } from "@/store";

/** This computer's agents as the app holds them when it is asked. */
export function currentLocalAgents(): LocalAgent[] {
	const state = useStore.getState();
	return localAgents({ ...state, relations: agentRelationsOfState(state) });
}

/** This computer's agents in the order they are offered, but those in
 * `except`, by their ids here; kept current. */
export function useOfferedAgents(except?: ReadonlySet<string>): LocalAgent[] {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const agentActivity = useStore((state) => state.agentActivity);
	const relations = useStore(agentRelationsOfState);
	return useMemo(
		() =>
			offeredInOrder(
				localAgents({ agents, projects, agentActivity, relations }).filter((agent) => !except?.has(agent.id)),
			),
		[agents, projects, agentActivity, relations, except],
	);
}

/** What an agent in a workspace is doing now: the app's own word where it
 * holds that agent's runtime, which a workspace's people answer only copies
 * when it is read; else what the workspace said. */
export function useAgentState(principal: TeamPrincipal | undefined): TeamAgentLiveState | undefined {
	const id = principal?.kind === "agent" ? principal.agentId : undefined;
	const live = useStore((state) => (id === undefined ? undefined : liveState(state.agentActivity[id])));
	return live ?? (principal?.kind === "agent" ? principal.state : undefined);
}
