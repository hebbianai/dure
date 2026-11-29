// What the Work view lists, in which sections and order. Every registered
// Agent appears, in every project and on every backend, with or without a
// pane, and so does a plain shell pane that runs a provider or that agents
// were started from. Who manages whom comes only from the relation owner
// (agentRelations.ts), who needs a person only from the needs-person order
// Next up keeps, what has a result only from agentResult, and which trees
// fold as ended only from the shared fold rule (endedFold.ts), and what is
// idle only from agentIdle; this module arranges what they say. Missing facts
// never exclude an entry: without a manager this list shows it is a top-level
// row in its project, without a project it is in the no-project group, and a
// tree that ended or that has rested for over an hour is folded at the bottom
// of its group, never left out. The module imports no store, i18n or React.
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import {
	type EndedFoldFacts,
	foldsAsEnded,
	foldsWholeTree,
} from "@/lib/agents/relations/endedFold";

/** Top level lists only the agents with no manager, each summing up what it
 * manages on its own row; Expand all lists every agent under its manager. */
export type WorkDepth = "top" | "all";

/** By project groups the list per project; otherwise it is one list. */
export type WorkGrouping = "project" | "none";

interface WorkViewEntry {
	/** The Agent id, or for a provider in a plain shell, its pane's key. */
	readonly key: string;
	readonly projectId?: string;
}

export interface WorkViewListFacts {
	/** Registered Agents in start order, as the store holds them. */
	readonly agents: readonly WorkViewEntry[];
	/** Plain shells the list shows. A shell is started by no one, so each is
	 * a top-level row, with the agents started from it below. One with no
	 * provider running in it is listed only for those agents, so it has no
	 * state of its own to end with: it is done with once they all are. */
	readonly shells: readonly (WorkViewEntry & { readonly runsProvider: boolean })[];
	readonly relations: AgentRelations;
	/** Entries a person is needed for, at any depth, in Next up's order
	 * (oldest wait first). */
	readonly needsYou: readonly string[];
	/** Entries with a result in the Work view's window (since the start of the
	 * local day), oldest first. */
	readonly resultsToday: readonly string[];
	/** Entries whose row reads Exited: their session is gone. An entry whose
	 * state is unknown is not among them. */
	readonly ended: readonly string[];
	/** Entries resting since over an hour ago (agentIdle), each with when it
	 * came to rest. */
	readonly idle: readonly {
		readonly key: string;
		readonly restingSince: number;
	}[];
	/** Registered projects, in the order the person keeps them. */
	readonly projects: readonly { readonly id: string; readonly name: string }[];
	readonly depth: WorkDepth;
	readonly grouping: WorkGrouping;
}

/** What a fold holds: a group's trees resting since over an hour ago, a
 * group's ended trees, or today's results below every group. */
export type WorkListFoldKind = "idle" | "ended" | "resultsToday";

type WorkGroupFoldKind = Exclude<WorkListFoldKind, "resultsToday">;
/** The folds every group has, in the order they follow its open rows. */
const GROUP_FOLDS: readonly WorkGroupFoldKind[] = ["idle", "ended"];

/** A folded part of the list: its rows show only while the person has it
 * open. */
export interface WorkListFold {
	/** The identity its open state is kept under. */
	readonly key: string;
	readonly kind: WorkListFoldKind;
	readonly rows: readonly WorkListRow[];
}

/** The fold of today's results, below every group. */
export const RESULTS_TODAY_FOLD_KEY = "results-today";

/** A group's identity in the list: its project, the agents with no
 * registered project, or the one list shown without grouping. */
export function workGroupKey(
	grouping: WorkGrouping,
	projectId: string | undefined,
): string {
	if (grouping === "none") return "all";
	return projectId === undefined ? "no-project" : `project:${projectId}`;
}

/** The key of one of a group's folds, such as `ended:project:<id>`. */
export function workFoldKey(kind: WorkGroupFoldKind, groupKey: string): string {
	return `${kind}:${groupKey}`;
}

export interface WorkListRow {
	readonly key: string;
	/** Its display manager when the row sits under it (Expand all). */
	readonly under?: string;
	/** How far below the group's top level the row sits; 0 for a root. */
	readonly level: number;
}

interface WorkListGroup {
	/** The group's identity in the list. */
	readonly key: string;
	/** The project the group's top-level agents belong to; absent for the
	 * group of agents with no registered project, and for the one list
	 * without grouping. */
	readonly projectId?: string;
	readonly projectName?: string;
	readonly rows: readonly WorkListRow[];
	/** Below its rows: the trees resting since over an hour ago, most recently
	 * come to rest first, then the trees in which every agent ended. A
	 * tree with anything needing a person or with a result today stays in
	 * `rows`. */
	readonly folds: readonly WorkListFold[];
}

export interface WorkViewList {
	/** Everything a person is needed for, at any depth; each row's path names
	 * its managers. */
	readonly needsYou: readonly WorkListRow[];
	readonly groups: readonly WorkListGroup[];
	/** Results since the start of the day, folded. An entry that needs a
	 * person is listed there instead. */
	readonly resultsToday: WorkListFold;
}

/** The latest of a tree's times; absent when it has none. */
function latestOf(
	tree: readonly string[],
	times: ReadonlyMap<string, number>,
): number | undefined {
	let latest: number | undefined;
	for (const key of tree) {
		const at = times.get(key);
		if (at !== undefined && (latest === undefined || at > latest)) latest = at;
	}
	return latest;
}

/** One entry's subtree below its own row, depth first in start order. */
function subtreeRows(
	relations: AgentRelations,
	root: string,
): WorkListRow[] {
	const rows: WorkListRow[] = [];
	const stack: WorkListRow[] = [...relations.managedBy(root)]
		.reverse()
		.map((key) => ({ key, under: root, level: 1 }));
	// The relation owner already broke every cycle, so this is a forest; the
	// guard only keeps a malformed one from looping.
	const seen = new Set<string>([root]);
	while (stack.length > 0) {
		const row = stack.pop() as WorkListRow;
		if (seen.has(row.key)) continue;
		seen.add(row.key);
		rows.push(row);
		const children = relations.managedBy(row.key);
		for (let index = children.length - 1; index >= 0; index -= 1) {
			stack.push({ key: children[index], under: row.key, level: row.level + 1 });
		}
	}
	return rows;
}

export function workViewList(facts: WorkViewListFacts): WorkViewList {
	const project = new Map<string, string | undefined>();
	for (const entry of [...facts.agents, ...facts.shells]) {
		project.set(entry.key, entry.projectId);
	}
	const known = new Set(facts.projects.map((candidate) => candidate.id));
	const groupOf = (key: string): string | undefined => {
		const id = project.get(key);
		return id !== undefined && known.has(id) ? id : undefined;
	};
	// Agents in start order, then shells; an entry whose display manager this
	// list does not show stands at the top level.
	const roots = [...project.keys()].filter((key) => {
		const manager = facts.relations.managerOf(key);
		return manager === undefined || !project.has(manager);
	});
	const listed = new Set(project.keys());
	const needsYou = facts.needsYou.filter((key) => listed.has(key));
	const waiting = new Set(needsYou);
	// A tree folds only when every entry in it is no news: nothing a person
	// must answer and no result today. It folds into Ended by the shared rule
	// (endedFold.ts), and otherwise into Idle when every entry is idle, by the
	// same whole-tree rule, so a tree that ended is Ended even though it is
	// idle too. A shell with no provider running in it has no state of its
	// own, so it is as ended and as idle as what it started.
	const stateless = facts.shells.flatMap((shell) =>
		shell.runsProvider ? [] : [shell.key],
	);
	const news = new Set([...waiting, ...facts.resultsToday]);
	const endedFacts: EndedFoldFacts = {
		ended: new Set([...facts.ended, ...stateless]),
		news,
	};
	const restingSince = new Map(
		facts.idle.map((entry) => [entry.key, entry.restingSince]),
	);
	const idleFacts = {
		takes: new Set([...restingSince.keys(), ...stateless]),
		news,
	};
	const foldOf = (root: string): WorkGroupFoldKind | undefined => {
		if (foldsAsEnded(facts.relations, root, endedFacts)) return "ended";
		return foldsWholeTree(facts.relations, root, idleFacts)
			? "idle"
			: undefined;
	};
	const rowsFor = (keys: readonly string[]): WorkListRow[] =>
		keys.flatMap((key) => [
			{ key, level: 0 },
			...(facts.depth === "all" ? subtreeRows(facts.relations, key) : []),
		]);
	const group = (
		identity: Pick<WorkListGroup, "key" | "projectId" | "projectName">,
		keys: readonly string[],
	): WorkListGroup => {
		const open: string[] = [];
		const folded: Record<
			WorkGroupFoldKind,
			{ key: string; restingSince?: number }[]
		> = { idle: [], ended: [] };
		for (const key of keys) {
			const kind = foldOf(key);
			if (kind === undefined) open.push(key);
			else if (kind === "ended") folded.ended.push({ key });
			else {
				const tree = [
					key,
					...subtreeRows(facts.relations, key).map((row) => row.key),
				];
				folded.idle.push({ key, restingSince: latestOf(tree, restingSince) });
			}
		}
		// Idle trees by when they last came to rest, so the longest at rest
		// is last. Every idle tree has an entry with a rest time (a shell
		// without a provider is listed only for what it started); ended trees
		// keep start order.
		folded.idle.sort(
			(left, right) => (right.restingSince ?? 0) - (left.restingSince ?? 0),
		);
		return {
			...identity,
			rows: rowsFor(open),
			folds: GROUP_FOLDS.map((kind) => ({
				key: workFoldKey(kind, identity.key),
				kind,
				rows: rowsFor(folded[kind].map((tree) => tree.key)),
			})),
		};
	};

	const groups: WorkListGroup[] = [];
	if (facts.grouping === "none") {
		if (roots.length > 0) {
			groups.push(group({ key: workGroupKey("none", undefined) }, roots));
		}
	} else {
		const rootsByGroup = new Map<string | undefined, string[]>();
		for (const key of roots) {
			const id = groupOf(key);
			const keys = rootsByGroup.get(id);
			if (keys) keys.push(key);
			else rootsByGroup.set(id, [key]);
		}
		for (const { id, name } of facts.projects) {
			const keys = rootsByGroup.get(id);
			if (keys) {
				groups.push(
					group(
						{
							key: workGroupKey("project", id),
							projectId: id,
							projectName: name,
						},
						keys,
					),
				);
			}
		}
		const unassigned = rootsByGroup.get(undefined);
		if (unassigned) {
			groups.push(
				group({ key: workGroupKey("project", undefined) }, unassigned),
			);
		}
	}

	return {
		needsYou: needsYou.map((key) => ({ key, level: 0 })),
		groups,
		resultsToday: {
			key: RESULTS_TODAY_FOLD_KEY,
			kind: "resultsToday",
			rows: facts.resultsToday
				.filter((key) => listed.has(key) && !waiting.has(key))
				.map((key) => ({ key, level: 0 })),
		},
	};
}

/** The keys of every fold the list has, empty or not. */
export function workListFoldKeys(list: WorkViewList): readonly string[] {
	return [
		...list.groups.flatMap((group) => group.folds.map((fold) => fold.key)),
		list.resultsToday.key,
	];
}

/** Every row the list draws, in reading order, a row shown twice (under
 * Needs you and again in its group) at each of its places: what a
 * Shift-click ranges over. A fold contributes its rows only while its key is
 * in `openFolds`. */
export function workListDrawnRows(
	list: WorkViewList,
	openFolds: readonly string[],
): readonly WorkListRow[] {
	const foldRows = (fold: WorkListFold) =>
		openFolds.includes(fold.key) ? fold.rows : [];
	return [
		...list.needsYou,
		...list.groups.flatMap((group) => [
			...group.rows,
			...group.folds.flatMap(foldRows),
		]),
		...foldRows(list.resultsToday),
	];
}

/** Every row the list shows, in reading order and each once, for keyboard
 * movement. A fold contributes its rows only while its key is in
 * `openFolds`. */
export function workListOrder(
	list: WorkViewList,
	openFolds: readonly string[],
): readonly string[] {
	return [...new Set(workListDrawnRows(list, openFolds).map((row) => row.key))];
}
