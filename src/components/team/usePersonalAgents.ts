// This computer's agents for the personal workspace (#2651), as the app
// holds them: the one place the team components read them from the store.
import { useMemo } from "react";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { type LocalAgent, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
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
