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
// of its group, or under its manager, never left out. Each group is a tree:
// a row that manages agents holds them, and opens to them where the person
// opened it or by its depth's default. The module imports no store, i18n or
// React.
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import {
	TREE_FOLDS,
	type TreeFold,
	type TreeFoldSets,
	treeFoldOf,
} from "@/lib/agents/relations/endedFold";

/** How a manager's row opens when the person has not opened or closed it:
 * Top level opens it while anything it manages is not folded away (see
 * WorkListManaged), Expand all opens every one and folds nothing under it. */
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
	/** Ended entries nobody can resume (missing provider conversation, checkout,
	 * or project): omitted from Ended folds when their whole subtree is ended
	 * and unresumable, without deleting any record or conversation. */
	readonly unresumable?: readonly string[];
	/** Entries resting since over an hour ago (agentIdle), each with when it
	 * came to rest. */
	readonly idle: readonly {
		readonly key: string;
		readonly restingSince: number;
	}[];
	/** Registered projects, in the order the person keeps them, each with what
	 * tells it from another of the same name. */
	readonly projects: readonly {
		readonly id: string;
		readonly name: string;
		readonly hint?: string;
	}[];
	readonly depth: WorkDepth;
	readonly grouping: WorkGrouping;
}

/** What a fold holds: the trees of a group, or of a manager, resting since
 * over an hour ago, the ones in which every agent ended, or today's results
 * below every group. */
export type WorkListFoldKind = TreeFold | "resultsToday";

/** A folded part of the list: its rows show only while the person has it
 * open. */
export interface WorkListFold {
	/** The identity its open state is kept under. */
	readonly key: string;
	readonly kind: WorkListFoldKind;
	/** The level its summary and its rows stand at. */
	readonly level: number;
	readonly rows: readonly WorkListRow[];
	/** On a manager's fold beyond WORK_LIST_MAX_LEVEL, which stands at its
	 * manager's own level: whose agents it folds, and the manager its rows
	 * stand under, so its summary names the managers from there down, as a
	 * capped row's path does. */
	readonly anchor?: WorkListFoldAnchor;
}

export interface WorkListFoldAnchor {
	readonly manager: string;
	readonly under: string;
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

/** The identity of what the row with `key` manages, which its folds are
 * keyed under, as a group's are under its key. */
export function workManagedKey(key: string): string {
	return `managed:${key}`;
}

/** The key of one of a branch's folds: a group's, such as
 * `ended:project:<id>`, or a manager's, such as `idle:managed:<key>`. */
export function workFoldKey(kind: TreeFold, branchKey: string): string {
	return `${kind}:${branchKey}`;
}

/** How many steps a row is indented at most. Deeper rows stand at this
 * level, so a deep tree never takes a narrow list's room for names, and
 * their path names the managers that stand at it with them. */
const WORK_LIST_MAX_LEVEL = 2;

export interface WorkListRow {
	readonly key: string;
	/** The manager whose row it stands under: its own, or for a row deeper
	 * than WORK_LIST_MAX_LEVEL the nearest one a level to its left, so its
	 * path names the managers between. Absent at the top of its list. */
	readonly under?: string;
	/** How many steps it is indented: how far below its group's top level it
	 * sits, up to WORK_LIST_MAX_LEVEL; 0 for a root. */
	readonly level: number;
	/** What it manages, on a row that manages agents. */
	readonly managed?: WorkListManaged;
}

/** One level of a tree: the trees open at it, then its folds (Idle, then
 * Ended), each holding whole trees in which everything is done with. */
export interface WorkListBranch {
	readonly rows: readonly WorkListRow[];
	readonly folds: readonly WorkListFold[];
}

/** What a manager's row holds: the agents it manages directly, each with
 * what it manages in turn. Under Top level, those whose whole tree is done
 * with (the shared fold rule: ended, or rested for over an hour, and no
 * news) fold into the row's own Idle and Ended; under Expand all every one
 * is a row. */
interface WorkListManaged extends WorkListBranch {
	/** Whether the row opens while the person has not opened or closed it.
	 * Top level opens it while anything it manages is not done with: it
	 * works, waits, needs a person or has a result today; once all of it
	 * rested for over an hour or ended, it stays closed. Expand all opens
	 * every one. */
	readonly openByDefault: boolean;
}

interface WorkListGroup extends WorkListBranch {
	/** The group's identity in the list. */
	readonly key: string;
	/** The project the group's top-level agents belong to; absent for the
	 * group of agents with no registered project, and for the one list
	 * without grouping. */
	readonly projectId?: string;
	readonly projectName?: string;
	/** What tells the project from another of the same name. */
	readonly projectHint?: string;
}

export interface WorkViewList {
	/** Everything a person is needed for, at any depth; each row's path names
	 * its managers. */
	readonly needsYou: readonly WorkListRow[];
	/** Each group's trees, its folds below its rows: the trees resting since
	 * over an hour ago, most recently come to rest first, then the trees in
	 * which every agent ended. A tree with anything needing a person or with
	 * a result today stays open. */
	readonly groups: readonly WorkListGroup[];
	/** Results since the start of the day, folded. An entry that needs a
	 * person is listed there instead. */
	readonly resultsToday: WorkListFold;
}

/** Where an entry's row stands in its tree. */
interface WorkListPlace {
	readonly key: string;
	/** How far below its group's top level it sits. */
	readonly depth: number;
	readonly under?: string;
	/** What it manages, in start order. */
	readonly children: readonly string[];
}

/** Each entry's place, top down from `roots`, each once and every manager
 * before what it manages. The relation owner already broke every cycle, so
 * this is a forest; the guard only keeps a malformed one from looping. No
 * recursion, so depth is unbounded. */
function workListPlaces(
	roots: readonly string[],
	relations: Pick<AgentRelations, "managedBy">,
): readonly WorkListPlace[] {
	const places: WorkListPlace[] = [];
	const seen = new Set<string>();
	const visit = (key: string, depth: number, under?: string) => {
		if (seen.has(key)) return false;
		seen.add(key);
		places.push({ key, depth, under, children: [] });
		return true;
	};
	for (const key of roots) visit(key, 0);
	for (let index = 0; index < places.length; index += 1) {
		const place = places[index];
		const depth = place.depth + 1;
		// Deeper than the last indented level, a row stands under the manager
		// its own manager stands under.
		const under = depth <= WORK_LIST_MAX_LEVEL ? place.key : place.under;
		const children = relations
			.managedBy(place.key)
			.filter((child) => visit(child, depth, under));
		places[index] = { ...place, children };
	}
	return places;
}

/** The fold a whole tree goes in; absent while it stays open. */
type WorkTreeFoldOf = (key: string) => TreeFold | undefined;

/** Under Expand all, what a row manages never folds. */
const NEVER_FOLDS: WorkTreeFoldOf = () => undefined;

interface WorkListTreeFacts {
	readonly relations: Pick<AgentRelations, "managedBy">;
	readonly depth: WorkDepth;
	/** The shared fold rule (endedFold.ts): absent while any of the tree is
	 * not done with. */
	readonly foldOf: WorkTreeFoldOf;
	/** Entries that cannot be resumed when ended. */
	readonly unresumable: ReadonlySet<string>;
	/** When each idle entry came to rest. */
	readonly restingSince: ReadonlyMap<string, number>;
}

/** Where a branch stands: the key its folds are kept under, their level, and
 * beyond WORK_LIST_MAX_LEVEL their anchor. */
type WorkBranchPlace = Pick<WorkListFold, "level" | "anchor"> & {
	readonly key: string;
};

/** Sibling trees as a branch at `place`: the trees `foldOf` leaves open,
 * then its Idle and Ended folds. */
type WorkBranchOf = (
	keys: readonly string[],
	place: WorkBranchPlace,
	foldOf: WorkTreeFoldOf,
) => WorkListBranch;

/** The rows of the trees from `roots`, built bottom up, each holding what it
 * manages: under Top level folded by the shared rule, as a group folds its
 * trees, under Expand all every one a row. Returns what makes a branch of
 * some of them, such as a group's roots. */
function workListTrees(
	roots: readonly string[],
	facts: WorkListTreeFacts,
): WorkBranchOf {
	const rows = new Map<string, WorkListRow>();
	// The latest rest in each tree, which orders an Idle fold.
	const latestRest = new Map<string, number>();
	// Subtrees containing at least one entry that can still be resumed.
	const hasResumable = new Set<string>();
	const rowOf = (key: string) => rows.get(key) as WorkListRow;
	const branch: WorkBranchOf = (keys, place, foldOf) => {
		const open: string[] = [];
		const folded: Record<TreeFold, string[]> = { idle: [], ended: [] };
		for (const key of keys) {
			const kind = foldOf(key);
			if (kind === "ended" && !hasResumable.has(key)) continue;
			(kind === undefined ? open : folded[kind]).push(key);
		}
		// Idle trees by when they last came to rest, so the longest at rest is
		// last. Every idle tree has an entry with a rest time (a shell without
		// a provider is listed only for what it started); ended trees keep
		// start order.
		folded.idle.sort(
			(left, right) =>
				(latestRest.get(right) ?? 0) - (latestRest.get(left) ?? 0),
		);
		return {
			rows: open.map(rowOf),
			folds: TREE_FOLDS.map((kind) => ({
				key: workFoldKey(kind, place.key),
				kind,
				level: place.level,
				rows: folded[kind].map(rowOf),
				...(place.anchor ? { anchor: place.anchor } : {}),
			})),
		};
	};
	const top = facts.depth === "top";
	const managedFoldOf = top ? facts.foldOf : NEVER_FOLDS;
	const levelOf = (depth: number) => Math.min(depth, WORK_LIST_MAX_LEVEL);
	const places = workListPlaces(roots, facts.relations);
	for (let index = places.length - 1; index >= 0; index -= 1) {
		const { key, depth, under, children } = places[index];
		let latest = facts.restingSince.get(key);
		for (const child of children) {
			const at = latestRest.get(child);
			if (at !== undefined && (latest === undefined || at > latest)) {
				latest = at;
			}
		}
		if (latest !== undefined) latestRest.set(key, latest);
		if (
			!facts.unresumable.has(key) ||
			children.some((child) => hasResumable.has(child))
		) {
			hasResumable.add(key);
		}
		// Beyond the last indented level, what it manages stands at its own
		// level, under the manager it stands under.
		const anchor =
			depth + 1 > WORK_LIST_MAX_LEVEL && under !== undefined
				? { manager: key, under }
				: undefined;
		const managedBranch =
			children.length === 0
				? undefined
				: branch(
						children,
						{ key: workManagedKey(key), level: levelOf(depth + 1), anchor },
						managedFoldOf,
					);
		const managed =
			managedBranch &&
			(managedBranch.rows.length > 0 ||
				managedBranch.folds.some((fold) => fold.rows.length > 0))
				? managedBranch
				: undefined;
		rows.set(key, {
			key,
			...(under === undefined ? {} : { under }),
			level: levelOf(depth),
			...(managed
				? {
						managed: {
							...managed,
							openByDefault: !top || managed.rows.length > 0,
						},
					}
				: {}),
		});
	}
	return branch;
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
	// must answer and no result today. It folds into Ended or Idle by the
	// shared rule (endedFold.ts). A shell with no provider running in it has
	// no state of its own, so it is as ended and as idle as what it started.
	const stateless = facts.shells.flatMap((shell) =>
		shell.runsProvider ? [] : [shell.key],
	);
	const restingSince = new Map(
		facts.idle.map((entry) => [entry.key, entry.restingSince]),
	);
	const foldSets: TreeFoldSets = {
		ended: new Set([...facts.ended, ...stateless]),
		idle: new Set([...restingSince.keys(), ...stateless]),
		news: new Set([...waiting, ...facts.resultsToday]),
	};

	const foldOf: WorkTreeFoldOf = (key) =>
		treeFoldOf(facts.relations, key, foldSets);
	const unresumable = new Set([...(facts.unresumable ?? []), ...stateless]);
	const branch = workListTrees(roots, {
		relations: facts.relations,
		depth: facts.depth,
		foldOf,
		unresumable,
		restingSince,
	});
	const group = (
		identity: Pick<
			WorkListGroup,
			"key" | "projectId" | "projectName" | "projectHint"
		>,
		keys: readonly string[],
	): WorkListGroup => ({
		...identity,
		...branch(keys, { key: identity.key, level: 0 }, foldOf),
	});
	const hasContent = (candidate: WorkListBranch) =>
		candidate.rows.length > 0 ||
		candidate.folds.some((fold) => fold.rows.length > 0);

	const groups: WorkListGroup[] = [];
	if (facts.grouping === "none") {
		if (roots.length > 0) {
			const built = group({ key: workGroupKey("none", undefined) }, roots);
			if (hasContent(built)) groups.push(built);
		}
	} else {
		const rootsByGroup = new Map<string | undefined, string[]>();
		for (const key of roots) {
			const id = groupOf(key);
			const keys = rootsByGroup.get(id);
			if (keys) keys.push(key);
			else rootsByGroup.set(id, [key]);
		}
		for (const { id, name, hint } of facts.projects) {
			const keys = rootsByGroup.get(id);
			if (keys) {
				const built = group(
					{
						key: workGroupKey("project", id),
						projectId: id,
						projectName: name,
						...(hint ? { projectHint: hint } : {}),
					},
					keys,
				);
				if (hasContent(built)) groups.push(built);
			}
		}
		const unassigned = rootsByGroup.get(undefined);
		if (unassigned) {
			const built = group(
				{ key: workGroupKey("project", undefined) },
				unassigned,
			);
			if (hasContent(built)) groups.push(built);
		}
	}

	return {
		needsYou: needsYou.map((key) => ({ key, level: 0 })),
		groups,
		resultsToday: {
			key: RESULTS_TODAY_FOLD_KEY,
			kind: "resultsToday",
			level: 0,
			rows: facts.resultsToday
				.filter((key) => listed.has(key) && !waiting.has(key))
				.map((key) => ({ key, level: 0 })),
		},
	};
}

/** Every branch of the list's trees: each group, then what each manager's
 * row holds, wherever it stands. */
function workListBranches(list: WorkViewList): readonly WorkListBranch[] {
	const branches: WorkListBranch[] = [...list.groups];
	for (let index = 0; index < branches.length; index += 1) {
		const { rows, folds } = branches[index];
		for (const row of [...rows, ...folds.flatMap((fold) => fold.rows)]) {
			if (row.managed) branches.push(row.managed);
		}
	}
	return branches;
}

/** The keys of every fold the list has, empty or not, under a manager's row
 * as well as below a group. */
export function workListFoldKeys(list: WorkViewList): readonly string[] {
	return [
		...workListBranches(list).flatMap((branch) =>
			branch.folds.map((fold) => fold.key),
		),
		list.resultsToday.key,
	];
}

/** Every row that manages agents, by its key, wherever it stands. */
export function workListManagers(
	list: WorkViewList,
): ReadonlyMap<string, WorkListRow> {
	const managers = new Map<string, WorkListRow>();
	for (const { rows, folds } of workListBranches(list)) {
		for (const row of [...rows, ...folds.flatMap((fold) => fold.rows)]) {
			if (row.managed) managers.set(row.key, row);
		}
	}
	return managers;
}

/** What the person opened and closed in the list. */
export interface WorkListOpen {
	/** The folds they opened (WorkListFold.key); every fold starts closed. */
	readonly folds: readonly string[];
	/** Each manager's row they opened (true) or closed (false), by its key;
	 * one they left alone opens by its default. */
	readonly managers: Readonly<Record<string, boolean>>;
}

/** Whether a row shows what it manages: as the person left it, otherwise by
 * its default. A row that manages none is never open. */
export function workRowOpen(
	row: WorkListRow,
	managers: WorkListOpen["managers"],
): boolean {
	return (
		row.managed !== undefined &&
		(managers[row.key] ?? row.managed.openByDefault)
	);
}

/** One line a branch draws: a row, or a fold that holds rows of its own. */
export type WorkListLine =
	| {
			readonly kind: "row";
			readonly row: WorkListRow;
			/** Whether it shows what it manages (workRowOpen). */
			readonly open: boolean;
	  }
	| { readonly kind: "fold"; readonly fold: WorkListFold };

/** The lines a branch draws in reading order: each row, followed while it is
 * open by the lines of what it manages, then the branch's folds. A fold with
 * no rows draws nothing. */
export function workBranchLines(
	branch: WorkListBranch,
	managers: WorkListOpen["managers"],
): readonly WorkListLine[] {
	const lines: WorkListLine[] = [];
	type Pending =
		| { readonly kind: "row"; readonly row: WorkListRow }
		| { readonly kind: "fold"; readonly fold: WorkListFold };
	const pending = (at: WorkListBranch): Pending[] => [
		...at.rows.map((row) => ({ kind: "row" as const, row })),
		...at.folds
			.filter((fold) => fold.rows.length > 0)
			.map((fold) => ({ kind: "fold" as const, fold })),
	];
	const stack = pending(branch).reverse();
	while (stack.length > 0) {
		const next = stack.pop() as Pending;
		if (next.kind === "fold") {
			lines.push(next);
			continue;
		}
		const open = workRowOpen(next.row, managers);
		lines.push({ kind: "row", row: next.row, open });
		if (open && next.row.managed) {
			stack.push(...pending(next.row.managed).reverse());
		}
	}
	return lines;
}

/** How many rows a fold shows while it is open, which its label counts: its
 * trees, each with what an open manager among them shows in turn. */
export function workFoldRowCount(
	fold: WorkListFold,
	managers: WorkListOpen["managers"],
): number {
	return workBranchLines({ rows: fold.rows, folds: [] }, managers).filter(
		(line) => line.kind === "row",
	).length;
}

/** Every row the list draws, in reading order, a row shown twice (under
 * Needs you and again in its group) at each of its places: what a
 * Shift-click ranges over. A fold contributes its rows only while it is
 * open, a manager's row what it manages only while it is open. */
export function workListDrawnRows(
	list: WorkViewList,
	open: WorkListOpen,
): readonly WorkListRow[] {
	const drawn = (branch: WorkListBranch): WorkListRow[] =>
		workBranchLines(branch, open.managers).flatMap((line) =>
			line.kind === "row"
				? [line.row]
				: open.folds.includes(line.fold.key)
					? drawn({ rows: line.fold.rows, folds: [] })
					: [],
		);
	return [
		...list.needsYou,
		...list.groups.flatMap(drawn),
		...drawn({ rows: [], folds: [list.resultsToday] }),
	];
}

/** Every row the list shows, in reading order and each once, for keyboard
 * movement. */
export function workListOrder(
	list: WorkViewList,
	open: WorkListOpen,
): readonly string[] {
	return [...new Set(workListDrawnRows(list, open).map((row) => row.key))];
}
