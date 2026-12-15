// Which trees a list folds away under "Idle" and "Ended": the ONE rule the
// desktop's Work view and the phone's home share. An agent is done with when
// its row reads Exited (Ended), or it has rested for over an hour (Idle), and
// it is no news: nothing a person must answer and no result in the list's
// window. A list folds a whole tree, its root and everything it manages, only
// when all of it is done with — the whole-tree rule every fold shares
// (`foldsWholeTree`). So a root stays open while anything below it works,
// needs a person or has a result, and an ended agent under a live manager
// stays with that manager: the phone's home lists it beside the manager, and
// the Work view, which opens a manager to what it manages, asks the same rule
// of each tree below the manager and folds it under the manager's row.
// Unknown never folds as Ended. Folding hides nothing for good: each list
// still shows the rows when the person opens the fold. The module imports no
// store, i18n or React, so the phone's build can share it.
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";

/** Whether `root` and every node below it are ones a fold `takes`, and none
 * of them is news. */
function foldsWholeTree(
	relations: Pick<AgentRelations, "managedBy">,
	root: string,
	takes: ReadonlySet<string>,
	news: ReadonlySet<string>,
): boolean {
	const stack = [root];
	// The relation owner already broke every cycle; the guard only keeps a
	// malformed forest from looping.
	const seen = new Set<string>();
	while (stack.length > 0) {
		const node = stack.pop() as string;
		if (seen.has(node)) continue;
		seen.add(node);
		if (!takes.has(node) || news.has(node)) return false;
		stack.push(...relations.managedBy(node));
	}
	return true;
}

/** The folds a list puts whole trees in, in the order they follow its open
 * rows: trees that rested for over an hour, then trees that ended. */
export const TREE_FOLDS = ["idle", "ended"] as const;
export type TreeFold = (typeof TREE_FOLDS)[number];

export interface TreeFoldSets {
	/** Nodes whose row reads Exited: their session is gone. A node whose
	 * state is unknown is not among them. */
	readonly ended: ReadonlySet<string>;
	/** Nodes resting since over an hour ago (agentIdle). */
	readonly idle: ReadonlySet<string>;
	/** Nodes that are still news: a person is needed for them, or they have a
	 * result in the list's window. */
	readonly news: ReadonlySet<string>;
}

/** Which fold takes `root`'s whole tree: Ended when all of it ended, else
 * Idle when all of it is idle, and none while any of it is news. A tree that
 * ended is idle too, so Ended is asked first. */
export function treeFoldOf(
	relations: Pick<AgentRelations, "managedBy">,
	root: string,
	sets: TreeFoldSets,
): TreeFold | undefined {
	if (foldsWholeTree(relations, root, sets.ended, sets.news)) return "ended";
	return foldsWholeTree(relations, root, sets.idle, sets.news) ? "idle" : undefined;
}
