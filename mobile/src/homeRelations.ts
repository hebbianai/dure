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
 * # Idle and ended trees fold by the desktop's rule
 *
 * Which rows home folds under Idle or Ended is the shared fold rule
 * (`@/lib/agents/relations/endedFold`) over this same forest: a row folds
 * when its whole tree, from its outermost manager down, ended, or rested
 * for over an hour, and none of it is news: it needs a person, or it has a
 * result today. A row its computer reports no state for, such as a plain
 * shell with no provider in it, never rests on its own: it is as idle as the
 * agents it started, as on the desktop's Work list.
 */

import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import {
	type AgentRelationEdge,
	type AgentRelationSummary,
	buildAgentRelations,
	summarizeAgentRelations,
} from "@/lib/agents/relations/agentRelations";
import { type TreeFold, treeFoldOf } from "@/lib/agents/relations/endedFold";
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
	/** When it came to rest, while that was over an hour ago on a computer
	 * that answers for it (`@/lib/agents/agentIdle`). */
	readonly idleSince?: number;
	/** It has a result from today: news, as a person being needed is. */
	readonly hasResult?: boolean;
	/** Its computer answers but reports no state for it, and nothing is
	 * starting it: it rests only through what it manages. */
	readonly stateless?: boolean;
}

/** The fold home puts a row's whole tree in. */
export interface HomeRowFold {
	readonly kind: TreeFold;
	/** For Idle: when its tree last came to rest, the latest of its rows. */
	readonly restingSince?: number;
}

export interface HomeRelations {
	/** Titles of the agents above the row's agent, outermost first. */
	path(view: HomeRelationRow): readonly string[];
	/** What the row's agent manages over its subtree; absent when nothing. */
	managed(view: HomeRelationRow): AgentRelationSummary | undefined;
	/** The fold its whole tree goes in; absent while the tree stays open. */
	fold(view: HomeRelationRow): HomeRowFold | undefined;
}

const agentNode = (agentId: string) => `agent:${agentId}`;
const rowNode = (sessionId: string) => `row:${sessionId}`;

/** The forest node a row stands for: its Agent when a computer named one,
 * else the row. Home keys what it remembers of an agent by it. */
export function homeNodeOf(
	view: Pick<HomeRelationRow, "row" | "agentId">,
): string {
	return view.agentId ? agentNode(view.agentId) : rowNode(view.row.sessionId);
}

/** The node the computer says manages the row's Agent: an Agent, or a row. */
export function managerNodeOf(
	view: Pick<HomeRelationRow, "agentId" | "managerAgentId" | "managerSessionId">,
): string | undefined {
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
	const idleSince = new Map<string, number>();
	const results = new Set<string>();
	const stateless: string[] = [];
	for (const view of rows) {
		const node = homeNodeOf(view);
		nodes.push(node);
		// The same agent listed twice is one node; its first row names it.
		if (titles.has(node)) continue;
		titles.set(node, view.row.title);
		if (view.need) needsPerson.set(node, view.need);
		if (view.ended) ended.add(node);
		if (view.idleSince !== undefined) idleSince.set(node, view.idleSince);
		if (view.hasResult) results.add(node);
		if (view.stateless) stateless.push(node);
		displayStates[node] = view.displayState;
		const manager = managerNodeOf(view);
		if (manager) edges.push({ child: node, manager, source: "computer_reported" });
	}
	const relations = buildAgentRelations(nodes, edges);
	const summaries = summarizeAgentRelations(relations, {
		needsPerson,
		displayStates,
	});
	const foldSets = {
		ended,
		// A stateless row is idle only as a manager: alone, it stays in view.
		idle: new Set([
			...idleSince.keys(),
			...stateless.filter((node) => relations.managedBy(node).length > 0),
		]),
		news: new Set([...needsPerson.keys(), ...results]),
	};
	const rootOf = (node: string) => relations.chain(node)[0] ?? node;
	const treeRests = new Map<string, number>();
	for (const [node, since] of idleSince) {
		const root = rootOf(node);
		treeRests.set(root, Math.max(since, treeRests.get(root) ?? since));
	}
	const foldOf = (root: string): HomeRowFold | undefined => {
		const kind = treeFoldOf(relations, root, foldSets);
		if (kind === undefined) return undefined;
		return kind === "idle" ? { kind, restingSince: treeRests.get(root) } : { kind };
	};
	// Every row of a tree asks about the same root; walk each tree once.
	const folds = new Map<string, HomeRowFold | undefined>();
	return {
		path: (view) =>
			relations.chain(homeNodeOf(view)).flatMap((node) => {
				const title = titles.get(node);
				return title === undefined ? [] : [title];
			}),
		managed: (view) => summaries.get(homeNodeOf(view)),
		fold: (view) => {
			const root = rootOf(homeNodeOf(view));
			if (!folds.has(root)) folds.set(root, foldOf(root));
			return folds.get(root);
		},
	};
}
