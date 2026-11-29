// Where a person put an agent among the agents that manage others: under one
// Agent, or at the top level. It is a fact like a recorded Run parent, kept on
// the Agent record and read by the one relation owner (agentRelationFacts.ts),
// where it wins over every recorded fact. Nothing here is inferred: the
// person names both sides. The module imports no store, i18n or React.
import { parseAgentRunParentAgentV1 } from "@/lib/agents/agentRunParent";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

/** Under the Agent `agentId`, or at the top level. */
export type AgentManagerChoiceV1 =
	| { readonly agentId: string }
	| { readonly topLevel: true };

/** The persisted choice. Anything malformed is dropped, which only leaves the
 * Agent to its recorded facts; it never invalidates the Agent record. */
export function parseAgentManagerChoiceV1(
	value: unknown,
): AgentManagerChoiceV1 | undefined {
	const agent = parseAgentRunParentAgentV1(value);
	if (agent) return agent;
	const candidate = asRecord(value);
	return candidate &&
		hasOnlyKeys(candidate, ["topLevel"]) &&
		candidate.topLevel === true
		? { topLevel: true }
		: undefined;
}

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
