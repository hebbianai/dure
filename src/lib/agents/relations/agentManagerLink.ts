// An Agent's manager link as its backend owns it (#1288): the parent its Run
// recorded, and where a person put it. This client keeps a copy of both on
// the Agent record (`runParent`, `managerChoice`), which the one relation
// owner reads (agentRelationFacts.ts); the backend's answer replaces the
// copy. The module imports no store, i18n or React.
import {
	type AgentRunParentV1,
	reconciledAgentRunParent,
	type RunParentedAgent,
} from "@/lib/agents/agentRunParent";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";

/** What a backend records of an Agent's manager. */
export interface AgentManagerLinkV1 {
	readonly runParent?: AgentRunParentV1;
	readonly managerChoice?: AgentManagerChoiceV1;
}

/** What recording a link reads and writes of an Agent. */
export interface ManagerLinkedAgent extends RunParentedAgent {
	readonly managerChoice?: AgentManagerChoiceV1;
}

export function sameAgentManagerChoice(
	left: AgentManagerChoiceV1 | undefined,
	right: AgentManagerChoiceV1 | undefined,
): boolean {
	return JSON.stringify(left) === JSON.stringify(right);
}

/** These Agents with the links their backend reported recorded, keyed by
 * Agent id; the same array when every Agent already records them. A fact the
 * backend did not report stays as it is. */
export function withReportedAgentManagerLinks<A extends ManagerLinkedAgent>(
	agents: readonly A[],
	reported: ReadonlyMap<string, AgentManagerLinkV1>,
): readonly A[] {
	let changed = false;
	const next = agents.map((agent) => {
		const link = reported.get(agent.id);
		if (!link) return agent;
		const runParent =
			link.runParent &&
			reconciledAgentRunParent(agent.runParent, link.runParent);
		const managerChoice =
			link.managerChoice &&
			!sameAgentManagerChoice(agent.managerChoice, link.managerChoice)
				? link.managerChoice
				: undefined;
		if (!runParent && !managerChoice) return agent;
		changed = true;
		return {
			...agent,
			...(runParent ? { runParent } : {}),
			...(managerChoice ? { managerChoice } : {}),
		};
	});
	return changed ? next : agents;
}

/** These Agents without the choice of those named, which their backend
 * refused to hold; the same array when none of them records one. */
export function withoutAgentManagerChoices<A extends ManagerLinkedAgent>(
	agents: readonly A[],
	agentIds: ReadonlySet<string>,
): readonly A[] {
	if (!agents.some((agent) => agentIds.has(agent.id) && agent.managerChoice)) {
		return agents;
	}
	return agents.map((agent) => {
		if (!agentIds.has(agent.id) || !agent.managerChoice) return agent;
		const { managerChoice: _dropped, ...rest } = agent;
		return rest as A;
	});
}
