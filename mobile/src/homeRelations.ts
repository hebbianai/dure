/**
 * Who manages whom among home's rows, through the desktop's one relation owner
 * (`@/lib/agents/relations/agentRelations`). Tauri/DOM 없이 시험된다.
 *
 * The phone records no relation of its own. Each computer names the Agent a
 * row shows and that Agent's display manager (`SessionPresentation.agentId`,
 * and `managerAgentId`, or `managerSessionId` for a plain shell row that
 * started it), and this file hands those facts to the shared forest, so
 * the phone nests agents to any depth with the desktop's own rules: a cycle is
 * broken and counted once, and a manager this phone has no row for is no
 * manager here.
 *
 * # Missing facts never hide a row
 *
 * A row with no Agent id (a plain shell, an older computer, a laptop that is
 * offline) is its own node and a root, keyed by its session. So is an agent
 * whose manager is not listed. Nothing is persisted: the forest is rebuilt from
 * whatever the computers said this time.
 *
 * # Ended trees fold by the desktop's rule
 *
 * Which rows home folds under Ended is the shared fold rule
 * (`@/lib/agents/relations/endedFold`) over this same forest: a row folds
 * when its whole tree, from its outermost manager down, ended and none of it
 * needs a person. A result never holds an ended tree open here, since the
 * phone only knows a result for an agent that waits (`recentlyFinished`).
 */

import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import {
	type AgentRelationEdge,
	type AgentRelationSummary,
	buildAgentRelations,
	summarizeAgentRelations,
} from "@/lib/agents/relations/agentRelations";
import { foldsAsEnded } from "@/lib/agents/relations/endedFold";
import type { UnifiedRow } from "./allSessions";

/** What this file reads of one home row. */
export interface HomeRelationRow {
	readonly row: Pick<UnifiedRow, "sessionId" | "title">;
	readonly agentId?: string;
	readonly managerAgentId?: string;
	readonly managerSessionId?: string;
	readonly displayState?: AgentDisplayState;
	readonly need?: NeedsPerson;
	/** Its row reads Exited on a computer that answers for it. */
	readonly ended?: boolean;
}

export interface HomeRelations {
	/** Titles of the agents above the row's agent, outermost first. */
	path(view: HomeRelationRow): readonly string[];
	/** What the row's agent manages over its subtree; absent when nothing. */
	managed(view: HomeRelationRow): AgentRelationSummary | undefined;
	/** Its whole tree ended and none of it needs a person, so home folds it
	 * under Ended. */
	foldsAsEnded(view: HomeRelationRow): boolean;
}

const agentNode = (agentId: string) => `agent:${agentId}`;
const rowNode = (sessionId: string) => `row:${sessionId}`;

/** The forest node a row stands for: its Agent when a computer named one, else the row. */
function nodeOf(view: HomeRelationRow): string {
	return view.agentId ? agentNode(view.agentId) : rowNode(view.row.sessionId);
}

/** The node the computer says manages the row's Agent: an Agent, or a row. */
function managerNodeOf(view: HomeRelationRow): string | undefined {
	if (!view.agentId) return undefined;
	if (view.managerAgentId) return agentNode(view.managerAgentId);
	return view.managerSessionId ? rowNode(view.managerSessionId) : undefined;
}

/**
 * The forest over these rows, in their listing order. That order is the
 * owner's start order, which only decides where a cycle breaks; a computer
 * reports managers from a forest that has none.
 */
export function homeRelations(rows: readonly HomeRelationRow[]): HomeRelations {
	const nodes: string[] = [];
	const edges: AgentRelationEdge[] = [];
	const titles = new Map<string, string>();
	const needsPerson = new Map<string, NeedsPerson>();
	const displayStates: Record<string, AgentDisplayState | undefined> = {};
	const ended = new Set<string>();
	for (const view of rows) {
		const node = nodeOf(view);
		nodes.push(node);
		// The same agent listed twice is one node; its first row names it.
		if (titles.has(node)) continue;
		titles.set(node, view.row.title);
		if (view.need) needsPerson.set(node, view.need);
		if (view.ended) ended.add(node);
		displayStates[node] = view.displayState;
		const manager = managerNodeOf(view);
		if (manager) edges.push({ child: node, manager, source: "computer_reported" });
	}
	const relations = buildAgentRelations(nodes, edges);
	const summaries = summarizeAgentRelations(relations, {
		needsPerson,
		displayStates,
	});
	const foldFacts = { ended, news: new Set(needsPerson.keys()) };
	// Every row of a tree asks about the same root; walk each tree once.
	const foldedRoots = new Map<string, boolean>();
	return {
		path: (view) =>
			relations.chain(nodeOf(view)).flatMap((node) => {
				const title = titles.get(node);
				return title === undefined ? [] : [title];
			}),
		managed: (view) => summaries.get(nodeOf(view)),
		foldsAsEnded: (view) => {
			const node = nodeOf(view);
			const root = relations.chain(node)[0] ?? node;
			let folded = foldedRoots.get(root);
			if (folded === undefined) {
				folded = foldsAsEnded(relations, root, foldFacts);
				foldedRoots.set(root, folded);
			}
			return folded;
		},
	};
}
