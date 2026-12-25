// Who a person can put agents under, read from the relation forest: the
// other agents of their project that can hold the link (on the backend that
// runs them, or, for agents no backend runs, another such agent; for a
// server's agents also this computer's in the same repository), never one
// below any of them. Likely managers come first, and each candidate carries
// what tells it apart from the others. The backend that runs them checks and
// records the choice (agentManagerChoiceState.ts). The module imports no
// store, i18n or React.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	type AgentManagerChoiceV1,
	overridesRunParent,
} from "@/lib/agents/relations/agentManagerChoice";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { pathBasename } from "@/lib/files/paths";

/** What choosing the candidates reads of an Agent. */
interface CandidateAgent {
	readonly id: string;
	readonly projectId: string;
	readonly managerChoice?: AgentManagerChoiceV1;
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
	/** Whether a person put any of them somewhere other than under the
	 * parent its Run recorded, so they can be put back. */
	readonly overridden: boolean;
	/** Likely managers, in start order: agents that already manage others,
	 * the current manager among them, and working agents. */
	readonly likely: readonly A[];
	/** Every other candidate, in start order. */
	readonly rest: readonly A[];
	/** For Agents a server runs, this computer's agents in their repository,
	 * likely ones first. Being put under one only changes where an Agent is
	 * listed. */
	readonly here: readonly A[];
}

/** Whether an Agent on the backend `moving` can go under one on `manager`
 * that its own backend does not run: a server's under this computer's, which
 * only changes where it is listed (#2823). The caller checks that both are in
 * one repository. */
function serverUnderThisComputer(
	moving: string | undefined,
	manager: string | undefined,
): boolean {
	return (moving ?? "local") !== "local" && manager === "local";
}

/** The Agents they can be put under: the others in their one project that
 * `backendOf` puts on their one backend (or on none, as they are), except
 * those below any of them, which would close a cycle; and for a server's, this
 * computer's agents in the copies `repositoryOf` counts as one repository.
 * Agents of different projects or backends have none. */
export function agentManagerCandidates<A extends CandidateAgent>(
	agentIds: readonly string[],
	agents: readonly A[],
	relations: AgentRelations,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	backendOf: (agent: A) => string | undefined = () => undefined,
	repositoryOf: (projectId: string) => string = (projectId) => projectId,
): AgentManagerCandidates<A> {
	const asked = new Set(agentIds);
	const moving = agents.filter((agent) => asked.has(agent.id));
	const places = new Set(
		moving.map((agent) => JSON.stringify([agent.projectId, backendOf(agent)])),
	);
	const managers = new Set(
		moving.map((agent) => relations.managerOf(agent.id)),
	);
	const likely: A[] = [];
	const rest: A[] = [];
	const here: { likely: A[]; rest: A[] } = { likely: [], rest: [] };
	if (places.size === 1) {
		const [place] = places;
		const server = backendOf(moving[0]);
		const repository = repositoryOf(moving[0].projectId);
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
			if (below.has(agent.id)) continue;
			const backend = backendOf(agent);
			const offered =
				JSON.stringify([agent.projectId, backend]) === place
					? { likely, rest }
					: serverUnderThisComputer(server, backend) &&
							repositoryOf(agent.projectId) === repository
						? here
						: undefined;
			if (!offered) continue;
			const manages = relations.managedBy(agent.id).length > 0;
			(manages || displayStates[agent.id] === "working"
				? offered.likely
				: offered.rest
			).push(agent);
		}
	}
	return {
		moving: moving.map((agent) => agent.id),
		manager: managers.size === 1 ? [...managers][0] : undefined,
		topLevel: moving.every(
			(agent) => relations.managerOf(agent.id) === undefined,
		),
		overridden: moving.some((agent) => overridesRunParent(agent.managerChoice)),
		likely,
		rest,
		here: [...here.likely, ...here.rest],
	};
}

/** The servers' Agents a list of what `managerId` manages can offer to put
 * under it while it shows nobody, in start order (#3557). `managerId` is one
 * of this computer's that no Agent manages and that has not ended; they are
 * those in the copies `repositoryOf` counts as its repository that no Agent
 * manages either, that a person did not put at the top level, and that have
 * not ended. A plain shell an Agent was started from manages nothing here.
 * Each of them is offered `managerId` by `here`, which offers it to more. */
export function unmanagedServerAgents<A extends CandidateAgent>(
	managerId: string,
	agents: readonly A[],
	relations: AgentRelations,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	backendOf: (agent: A) => string | undefined,
	repositoryOf: (projectId: string) => string,
): readonly A[] {
	const ids = new Set(agents.map((agent) => agent.id));
	const underAgent = (id: string) => {
		const above = relations.managerOf(id);
		return above !== undefined && ids.has(above);
	};
	const ended = (id: string) => displayStates[id] === "exited";
	const manager = agents.find((agent) => agent.id === managerId);
	if (!manager || underAgent(managerId) || ended(managerId)) return [];
	const backend = backendOf(manager);
	const repository = repositoryOf(manager.projectId);
	return agents.filter(
		(agent) =>
			serverUnderThisComputer(backendOf(agent), backend) &&
			repositoryOf(agent.projectId) === repository &&
			!underAgent(agent.id) &&
			!(agent.managerChoice && "topLevel" in agent.managerChoice) &&
			!ended(agent.id),
	);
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
