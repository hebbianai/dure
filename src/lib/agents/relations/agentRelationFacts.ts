// The client's relation facts, read from its Agents and its plain shells,
// and the forest they build. Every edge today is a Run parent the client
// recorded when it presented the Run (agentRunParent.ts) — the parent Agent,
// the parent Session's lead, or the plain shell showing that Session or
// whose pane showed it before — so nothing here reads a backend or persists
// anything. The forest is rebuilt only when what it reads changes — Agent ids
// and order, Run parents, runtime Sessions and the shells' Sessions, current
// and past — so a title, attention or output change never rebuilds it.
import {
	type AgentRunLead,
	agentRunParentKey,
	createAgentRunLeadsResolver,
	isAgentRunParentAgent,
	type RunParentedAgent,
} from "@/lib/agents/agentRunParent";
import {
	type AgentRelationEdge,
	type AgentRelationSource,
	type AgentRelations,
	buildAgentRelations,
} from "@/lib/agents/relations/agentRelations";
import {
	type ShellRelationNodeIndex,
	shellRelationNodeIndexOf,
} from "@/lib/agents/relations/shellRelationNodes";
import { shellPaneProvider } from "@/lib/spaces/shellRow";
import type { AppState } from "@/store";

/** What the forest is built from: the Agents in start order, and the plain
 * shells that can be a lead. */
export interface AgentRelationFacts {
	readonly agents: readonly RunParentedAgent[];
	readonly shells: ShellRelationNodeIndex;
}

const RUN_LEAD_SOURCE: Readonly<
	Record<AgentRunLead<unknown, unknown>["by"], AgentRelationSource>
> = {
	session: "run_parent_session",
	recorded: "run_parent_recorded",
	shell: "run_parent_shell",
};

/** Every relation fact these Agents record, with its source. A Run parent
 * that names an Agent is that fact as it is; an Agent outside this client's
 * list leaves the worker a root (buildAgentRelations). */
export function agentRelationEdges(
	facts: AgentRelationFacts,
): AgentRelationEdge[] {
	const leadsOf = createAgentRunLeadsResolver(facts.agents, facts.shells.nodes);
	const edges: AgentRelationEdge[] = [];
	for (const agent of facts.agents) {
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
			agent.runParent === undefined
				? undefined
				: JSON.stringify(agent.runParent),
			binding === undefined ? undefined : agentRunParentKey(binding),
		);
	}
	// The counts keep an Agent's facts from ever reading as a shell's, and a
	// shell's past Sessions from reading as the next shell. A shell never has
	// a parent, and its key is its Session, so its key and the Sessions its
	// panes showed before are all it adds.
	projection.push(String(agents.length));
	for (const shell of shells.nodes) {
		projection.push(
			shell.key,
			String(shell.predecessors.length),
			...shell.predecessors.map(agentRunParentKey),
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

/** The relations the store's facts make now, for code outside React. */
export function agentRelationsOfState(
	state: Pick<AppState, "agents" | "layouts" | "spaces">,
): AgentRelations {
	return agentRelationsOf(agentRelationFactsOf(state));
}

/** Whether an Agent's display manager is an agent that follows it: another
 * Agent, or a provider running in the plain shell it was started from. A
 * Run a person typed into a plain shell has that person for its lead. */
export function isManagedByAnAgent(
	state: Pick<
		AppState,
		"agents" | "layouts" | "spaces" | "sessionAgentPin" | "sessionAgent"
	>,
	agentId: string,
): boolean {
	const manager = agentRelationsOfState(state).managerOf(agentId);
	if (manager === undefined) return false;
	const shell = shellRelationNodeIndexOf(state).byKey.get(manager);
	return (
		!shell ||
		shell.panes.some((pane) => shellPaneProvider(pane.sessionId, state) !== null)
	);
}
