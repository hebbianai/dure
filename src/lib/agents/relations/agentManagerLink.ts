// An Agent's manager link as its backend owns it (#1288): the parent its Run
// recorded, and where a person put it. This client keeps a copy of both on
// the Agent record (`runParent`, `managerChoice`), which the one relation
// owner reads (agentRelationFacts.ts); the backend's answer replaces the
// copy. The module imports no store, i18n or React.
import {
	type AgentRunParentV1,
	type RunParentedAgent,
	reconciledAgentRunParent,
} from "@/lib/agents/agentRunParent";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";

/** What a backend records of an Agent's manager. Its choice is null when the
 * backend keeps choices and has none, and left out when it doesn't say. */
export interface AgentManagerLinkV1 {
	readonly runParent?: AgentRunParentV1;
	readonly managerChoice?: AgentManagerChoiceV1 | null;
	/** Whether the parent is told nothing of the Agent (#4149); left out when
	 * the backend doesn't say. */
	readonly leadNotTold?: boolean;
	readonly noticeParentId?: string;
}

/** What recording a link reads and writes of an Agent. */
export interface ManagerLinkedAgent extends RunParentedAgent {
	readonly managerChoice?: AgentManagerChoiceV1;
	readonly leadNotTold?: true;
}

export function sameAgentManagerChoice(
	left: AgentManagerChoiceV1 | undefined,
	right: AgentManagerChoiceV1 | undefined,
): boolean {
	return JSON.stringify(left) === JSON.stringify(right);
}

/** These Agents with the links their backend reported recorded, keyed by
 * Agent id; the same array when every Agent already records them. A fact the
 * backend said nothing of stays as it is. */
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
			link.managerChoice === undefined
				? agent.managerChoice
				: (link.managerChoice ?? undefined);
		const noticeParentId = link.leadNotTold === undefined && link.noticeParentId === undefined
			? agent.noticeParentId : link.noticeParentId;
		const leadNotTold = link.leadNotTold ?? agent.leadNotTold === true;
		if (
			!runParent &&
			noticeParentId === agent.noticeParentId &&
			leadNotTold === (agent.leadNotTold === true) &&
			sameAgentManagerChoice(agent.managerChoice, managerChoice)
		) {
			return agent;
		}
		changed = true;
		const { leadNotTold: _replaced, noticeParentId: _oldLead, ...rest } = agent;
		return withManagerChoice(
			{
				...rest,
				...(runParent ? { runParent } : {}),
				...(noticeParentId ? { noticeParentId } : {}),
				...(leadNotTold ? { leadNotTold } : {}),
			} as A,
			managerChoice,
		);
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
		...(link?.noticeParentId && test(link.noticeParentId) ? {noticeParentId:link.noticeParentId} : {}),
		...(runParent && test(started) ? { runParent } : {}),
		...(managerChoice !== undefined && test(chosen) ? { managerChoice } : {}),
	};
}

/** The link of an Agent a server runs (#2823), from what the server answered
 * and what this computer's backend did (`here`), each undefined until then.
 * This computer's record stands over what the server says, whose word never
 * puts the Agent under one that runs here: the server can only mean one of its
 * own with the same ID. Until this computer's backend answered, the Agent
 * stays under the one here it is shown under. */
export function serverAgentManagerLink(
	agent: ManagerLinkedAgent,
	server: AgentManagerLinkV1 | undefined,
	here: AgentManagerLinkV1 | undefined,
	runsHere: (agentId: string) => boolean,
): AgentManagerLinkV1 {
	const isHere = (managerId: string | undefined) =>
		managerId !== undefined && runsHere(managerId);
	const shown = factsWhere(agent, isHere);
	const recorded = here ?? shown;
	const said = factsWhere(server, (managerId) => !isHere(managerId));
	// The server says whether the Run reports at all, and this computer whether
	// a report reaches its agent here: never once it keeps that Run no more.
	const missed = shown.runParent && here && (here.leadNotTold || !here.runParent);
	// Until this computer answered, the server's word alone clears nothing.
	const unsure = shown.runParent && !here && !server?.leadNotTold;
	const leadNotTold = missed ? true : unsure ? undefined : server?.leadNotTold;
	return {
		...said,
		...recorded,
		// Where neither has a choice, only the one that keeps the choice shown
		// can say that it is gone.
		managerChoice:
			recorded.managerChoice ||
			said.managerChoice ||
			(shown.managerChoice ? recorded : said).managerChoice,
		...(leadNotTold === undefined ? {} : { leadNotTold }),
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
