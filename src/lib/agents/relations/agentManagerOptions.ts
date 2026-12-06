// Who a person can put agents under, read from the relation forest: the
// other agents of their project, never one below any of them. Likely managers
// come first, and each candidate carries what tells it apart from the others.
// The backend that runs them checks and records the choice
// (agentManagerChoiceState.ts). The module imports no store, i18n or React.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { pathBasename } from "@/lib/files/paths";

/** What choosing the candidates reads of an Agent. */
interface CandidateAgent {
	readonly id: string;
	readonly projectId: string;
}

export interface AgentManagerCandidates<A> {
	/** The Agents being moved: those of the ids asked about that are Agents,
	 * in start order. */
	readonly moving: readonly string[];
	/** The display manager they all have now: an Agent, or the plain shell
	 * they were started from. Absent when they are at the top level or under
	 * different managers. */
	readonly manager: string | undefined;
	/** Whether every one of them is at the top level already. */
	readonly topLevel: boolean;
	/** Likely managers, in start order: agents that already manage others,
	 * the current manager among them, and working agents. */
	readonly likely: readonly A[];
	/** Every other candidate, in start order. */
	readonly rest: readonly A[];
}

/** The Agents they can be put under: the others in their one project, except
 * those below any of them, which would close a cycle. Agents of different
 * projects have none. */
export function agentManagerCandidates<A extends CandidateAgent>(
	agentIds: readonly string[],
	agents: readonly A[],
	relations: AgentRelations,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
): AgentManagerCandidates<A> {
	const asked = new Set(agentIds);
	const moving = agents.filter((agent) => asked.has(agent.id));
	const projects = new Set(moving.map((agent) => agent.projectId));
	const managers = new Set(
		moving.map((agent) => relations.managerOf(agent.id)),
	);
	const likely: A[] = [];
	const rest: A[] = [];
	if (projects.size === 1) {
		const [projectId] = projects;
		// The forest has no cycles; an agent below two moving ones is one
		// visit.
		const below = new Set(moving.map((agent) => agent.id));
		const visit = [...below];
		for (let index = 0; index < visit.length; index += 1) {
			for (const child of relations.managedBy(visit[index])) {
				if (below.has(child)) continue;
				below.add(child);
				visit.push(child);
			}
		}
		for (const agent of agents) {
			if (agent.projectId !== projectId || below.has(agent.id)) continue;
			const manages = relations.managedBy(agent.id).length > 0;
			(manages || displayStates[agent.id] === "working" ? likely : rest).push(
				agent,
			);
		}
	}
	return {
		moving: moving.map((agent) => agent.id),
		manager: managers.size === 1 ? [...managers][0] : undefined,
		topLevel: moving.every(
			(agent) => relations.managerOf(agent.id) === undefined,
		),
		likely,
		rest,
	};
}

/** What a candidate's row shows muted beside its title, to tell it apart:
 * where it works when another candidate shares its title, otherwise when it
 * was last active. */
export type AgentManagerCandidateDetail =
	| { readonly kind: "where"; readonly text: string }
	| { readonly kind: "active"; readonly at: number };

export interface AgentManagerCandidateFacts {
	readonly id: string;
	readonly title: string;
	/** Its immutable launch slug. */
	readonly name: string;
	readonly branch: string;
	readonly worktreePath: string;
	readonly activityAt?: number;
}

/** Where an agent works, in the order tried: the first that tells every
 * candidate sharing a title apart is shown, and the launch slug is the last
 * resort. */
const WHERE: readonly ((candidate: AgentManagerCandidateFacts) => string)[] = [
	(candidate) => candidate.branch,
	(candidate) => pathBasename(candidate.worktreePath, ""),
	(candidate) => candidate.name,
];

function tellsApart(
	group: readonly AgentManagerCandidateFacts[],
	where: (candidate: AgentManagerCandidateFacts) => string,
): boolean {
	const values = group.map(where);
	return values.every(Boolean) && new Set(values).size === values.length;
}

/** Each candidate's detail, by Agent id; one with nothing to show has none. */
export function agentManagerCandidateDetails(
	candidates: readonly AgentManagerCandidateFacts[],
): ReadonlyMap<string, AgentManagerCandidateDetail> {
	const byTitle = new Map<string, AgentManagerCandidateFacts[]>();
	for (const candidate of candidates) {
		const group = byTitle.get(candidate.title);
		if (group) group.push(candidate);
		else byTitle.set(candidate.title, [candidate]);
	}
	const details = new Map<string, AgentManagerCandidateDetail>();
	for (const group of byTitle.values()) {
		if (group.length === 1) {
			const [only] = group;
			if (only.activityAt !== undefined) {
				details.set(only.id, { kind: "active", at: only.activityAt });
			}
			continue;
		}
		const where =
			WHERE.find((field) => tellsApart(group, field)) ??
			WHERE[WHERE.length - 1];
		for (const candidate of group) {
			const text = where(candidate);
			if (text) details.set(candidate.id, { kind: "where", text });
		}
	}
	return details;
}
