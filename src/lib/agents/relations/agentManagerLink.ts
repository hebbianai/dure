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

/** The facts of `link` whose manager passes `test`: the Agent it names, if it
 * names one. */
function factsWhere(
	link: AgentManagerLinkV1 | undefined,
	test: (managerId: string | undefined) => boolean,
): AgentManagerLinkV1 {
	const { runParent, managerChoice } = link ?? {};
	const started =
		runParent &&
		("agentId" in runParent ? runParent.agentId : runParent.leadAgentId);
	const chosen =
		managerChoice && "agentId" in managerChoice
			? managerChoice.agentId
			: undefined;
	return {
		...(runParent && test(started) ? { runParent } : {}),
		...(managerChoice && test(chosen) ? { managerChoice } : {}),
	};
}

/** The link of an Agent a server runs (#2823). What this computer's backend
 * recorded of it (`here`) stands over what the server says, whose word never
 * puts it under an agent that runs elsewhere (`elsewhere`): the server can
 * only mean one of its own with the same ID. Until this computer's backend
 * answered, the Agent stays under the one of this computer's it is shown
 * under. */
export function serverAgentManagerLink(
	agent: ManagerLinkedAgent,
	server: AgentManagerLinkV1 | undefined,
	here: AgentManagerLinkV1 | "unanswered" | undefined,
	elsewhere: (managerId: string) => boolean,
): AgentManagerLinkV1 {
	const runsElsewhere = (managerId: string | undefined) =>
		managerId !== undefined && elsewhere(managerId);
	return {
		...factsWhere(server, (managerId) => !runsElsewhere(managerId)),
		...(here === "unanswered" ? factsWhere(agent, runsElsewhere) : here),
	};
}

/** `facts` with this choice, or without one. */
export function withManagerChoice<T extends AgentManagerLinkV1>(
	facts: T,
	managerChoice: AgentManagerChoiceV1 | undefined,
): T {
	const { managerChoice: _replaced, ...rest } = facts;
	return (managerChoice ? { ...rest, managerChoice } : rest) as T;
}
