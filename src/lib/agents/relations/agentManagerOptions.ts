// What a person can choose as an agent's manager, read from the relation
// forest: the other agents of its project, never one below it. The module
// imports no store, i18n or React.
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";

/** What a person can choose for one agent's manager. */
export interface AgentManagerOptions {
	/** Its display manager now: an Agent, or the plain shell it was started
	 * from. Absent at the top level. */
	readonly manager: string | undefined;
	/** The Agents it can be put under, in start order: the others in its
	 * project, except those below it, which would close a cycle. */
	readonly candidates: readonly string[];
}

export function agentManagerOptions(
	agentId: string,
	agents: readonly { readonly id: string; readonly projectId: string }[],
	relations: AgentRelations,
): AgentManagerOptions {
	const projectId = agents.find((agent) => agent.id === agentId)?.projectId;
	// The forest has no cycles, so each agent below is reached once.
	const below = new Set([agentId]);
	const visit = [agentId];
	for (let index = 0; index < visit.length; index += 1) {
		for (const child of relations.managedBy(visit[index])) {
			below.add(child);
			visit.push(child);
		}
	}
	return {
		manager: relations.managerOf(agentId),
		candidates:
			projectId === undefined
				? []
				: agents
						.filter(
							(agent) => agent.projectId === projectId && !below.has(agent.id),
						)
						.map((agent) => agent.id),
	};
}
