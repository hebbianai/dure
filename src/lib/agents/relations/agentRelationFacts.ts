// The client's relation facts, read from its Agents and its plain shells,
// and the forest they build. An edge is where a person put the Agent
// (agentManagerChoice.ts), or a Run parent the client recorded when it
// presented the Run, both as the Agent's backend reports them
// (agentManagerLinkSync.ts) — the parent Agent, the parent
// Session's lead, the plain shell showing that Session, or what a pane that
// showed it before is now — so nothing here reads a backend or persists
// anything. The forest is rebuilt only when what it reads changes — Agent ids
// and order, manager choices, Run parents, runtime Sessions, the shells'
// Sessions and the panes' past Sessions — so a title, attention or output
// change never rebuilds it.
import {
	type AgentRunLead,
	agentRunParentKey,
	createAgentRunLeadResolver,
	createAgentRunLeadsResolver,
	isAgentRunParentAgent,
	type RunParentedAgent,
} from "@/lib/agents/agentRunParent";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import {
	type AgentRelationEdge,
	type AgentRelationSource,
	type AgentRelations,
	buildAgentRelations,
} from "@/lib/agents/relations/agentRelations";
import {
	NO_SHELL_RELATION_NODES,
	pastSessionHolderKey,
	type ShellRelationNodeIndex,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";
import type { AppState } from "@/store";

/** What the forest reads of an Agent. */
interface RelationAgent extends RunParentedAgent {
	readonly managerChoice?: AgentManagerChoiceV1;
}

/** What the forest is built from: the Agents in start order, and the plain
 * shells and past Sessions that can name a lead. */
export interface AgentRelationFacts {
	readonly agents: readonly RelationAgent[];
	readonly shells: ShellRelationNodeIndex;
}

const RUN_LEAD_SOURCE: Readonly<
	Record<AgentRunLead<unknown, unknown>["by"], AgentRelationSource>
> = {
	session: "run_parent_session",
	recorded: "run_parent_recorded",
	shell: "run_parent_shell",
	// The Agent a shell was converted into is still the shell the Run was
	// started in.
	pane: "run_parent_shell",
};

/** Every relation fact these Agents record, with its source. A person's
 * choice and a Run parent that name an Agent are that fact as they are; an
 * Agent outside this client's list leaves the worker a root
 * (buildAgentRelations). */
export function agentRelationEdges(
	facts: AgentRelationFacts,
): AgentRelationEdge[] {
	const leadsOf = createAgentRunLeadsResolver(
		facts.agents,
		facts.shells.nodes,
		facts.shells.pastSessions,
	);
	const edges: AgentRelationEdge[] = [];
	for (const agent of facts.agents) {
		const choice = agent.managerChoice;
		if (choice && "agentId" in choice) {
			edges.push({
				child: agent.id,
				manager: choice.agentId,
				source: "person_chosen",
			});
		}
		const parent = agent.runParent;
		if (parent && isAgentRunParentAgent(parent)) {
			edges.push({
				child: agent.id,
				manager: parent.agentId,
				source: "run_parent_agent",
			});
		}
		for (const lead of leadsOf(agent)) {
			edges.push({
				child: agent.id,
				manager: lead.by === "shell" ? lead.lead.key : lead.lead.id,
				source: RUN_LEAD_SOURCE[lead.by],
			});
		}
	}
	return edges;
}

/** The Agent each of these Agents' Runs reports to: the one that started it,
 * wherever a person put it since. None for one started from a plain shell. */
export function runReportsToOf(
	agents: readonly RunParentedAgent[],
): (agent: RunParentedAgent) => string | undefined {
	const sessionLeadOf = createAgentRunLeadResolver(agents);
	return (agent) =>
		agent.runParent && isAgentRunParentAgent(agent.runParent)
			? agent.runParent.agentId
			: sessionLeadOf(agent)?.id;
}

/** The manager feed can name a Run this client hasn't listed yet. Include
 * its facts without adding nodes or replacing the visible forest's cache. */
export function unlistedChildrenOf(agents: readonly RelationAgent[], missing: readonly RelationAgent[]) {
	return buildAgentRelations(
		agents.map(({ id }) => id),
		agentRelationEdges({ agents: [...agents, ...missing], shells: NO_SHELL_RELATION_NODES }),
		missing.filter(({ managerChoice }) => managerChoice && "topLevel" in managerChoice).map(({ id }) => id),
	).unlistedChildren;
}

type RelationProjection = readonly (string | undefined)[];

/** What the forest reads of each Agent and shell, in order. */
function relationProjection({
	agents,
	shells,
}: AgentRelationFacts): RelationProjection {
	const projection: (string | undefined)[] = [];
	for (const agent of agents) {
		const binding = agent.runtimeBinding;
		projection.push(
			agent.id,
			agent.managerChoice === undefined
				? undefined
				: JSON.stringify(agent.managerChoice),
			agent.runParent === undefined
				? undefined
				: JSON.stringify(agent.runParent),
			binding === undefined ? undefined : agentRunParentKey(binding),
		);
	}
	// The counts keep an Agent's facts from ever reading as a shell's, and a
	// shell's from reading as a past Session's. A shell never has a parent,
	// and its key is its Session, so the key is all it adds; a past Session
	// adds itself and what holds it.
	projection.push(String(agents.length));
	for (const shell of shells.nodes) projection.push(shell.key);
	projection.push(String(shells.nodes.length));
	for (const past of shells.pastSessions) {
		projection.push(
			agentRunParentKey(past.session),
			pastSessionHolderKey(past.holder),
		);
	}
	return projection;
}

function sameProjection(
	left: RelationProjection,
	right: RelationProjection,
): boolean {
	return (
		left.length === right.length &&
		left.every((value, index) => value === right[index])
	);
}

let cache: {
	projection: RelationProjection;
	relations: AgentRelations;
} = { projection: [], relations: buildAgentRelations([], []) };

/** The relations of these Agents and shells, Agents in their order (the
 * store's order is start order), then the shells. Equal relation facts keep
 * the previous forest, so memos keyed on it survive unrelated edits. The
 * facts are compared on every call, never the arrays' identity: a caller may
 * hand in an array it grows. */
export function agentRelationsOf(facts: AgentRelationFacts): AgentRelations {
	const projection = relationProjection(facts);
	if (sameProjection(cache.projection, projection)) return cache.relations;
	const relations = buildAgentRelations(
		[
			...facts.agents.map((agent) => agent.id),
			...facts.shells.nodes.map((shell) => shell.key),
		],
		agentRelationEdges(facts),
		facts.agents
			.filter(
				(agent) => agent.managerChoice && "topLevel" in agent.managerChoice,
			)
			.map((agent) => agent.id),
	);
	cache = { projection, relations };
	return relations;
}

/** The relation facts the store holds now: its Agents, and the shells of
 * every Space's saved layout. */
export function agentRelationFactsOf(
	state: Pick<AppState, "agents" | "layouts" | "spaces">,
): AgentRelationFacts {
	return { agents: state.agents, shells: shellRelationNodeIndexOf(state) };
}

let stateCache:
	| {
			agents: AgentRelationFacts["agents"];
			shells: ShellRelationNodeIndex;
			relations: AgentRelations;
	  }
	| undefined;

/** The relations the store's facts make now, for code outside React and for
 * selectors. A store snapshot replaces its Agents array on every edit and
 * keeps its shells index until a shell changes, so the same two give the
 * same forest without comparing the facts again. */
export function agentRelationsOfState(
	state: Pick<AppState, "agents" | "layouts" | "spaces">,
): AgentRelations {
	const facts = agentRelationFactsOf(state);
	const cached = stateCache;
	if (cached?.agents === facts.agents && cached.shells === facts.shells) {
		return cached.relations;
	}
	const relations = agentRelationsOf(facts);
	stateCache = { agents: facts.agents, shells: facts.shells, relations };
	return relations;
}
