// Which agents a list folds away under "Ended": the ONE rule the desktop's
// Work view and the phone's home share. An agent is done with when its row
// reads Exited and it is no news: nothing a person must answer and no result
// in the list's window. A list folds a whole tree, its root and everything it
// manages, only when all of it is done with — the whole-tree rule every fold
// shares (`foldsWholeTree`; Idle folds by it too). So a root stays open while
// anything below it works, is unknown, needs a person or has a result, and an
// ended agent under a live manager stays beside that manager. Unknown never
// folds as Ended. Folding hides nothing for good: each list still shows the rows when
// the person opens the fold. The module imports no store, i18n or React, so
// the phone's build can share it.
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";

/** What a fold of whole trees reads. */
export interface TreeFoldFacts {
	/** Nodes the fold may take: those it is about, such as the ended ones. */
	readonly takes: ReadonlySet<string>;
	/** Nodes that are still news: a person is needed for them, or they have a
	 * result in the list's window. */
	readonly news: ReadonlySet<string>;
}

/** Whether a fold takes `root`'s whole tree: `root` and every node below it
 * are ones it takes, and none of them is news. */
export function foldsWholeTree(
	relations: Pick<AgentRelations, "managedBy">,
	root: string,
	facts: TreeFoldFacts,
): boolean {
	const stack = [root];
	// The relation owner already broke every cycle; the guard only keeps a
	// malformed forest from looping.
	const seen = new Set<string>();
	while (stack.length > 0) {
		const node = stack.pop() as string;
		if (seen.has(node)) continue;
		seen.add(node);
		if (!facts.takes.has(node) || facts.news.has(node)) return false;
		stack.push(...relations.managedBy(node));
	}
	return true;
}

export interface EndedFoldFacts {
	/** Nodes whose row reads Exited: their session is gone. A node whose
	 * state is unknown is not among them. */
	readonly ended: ReadonlySet<string>;
	/** Nodes that are still news: a person is needed for them, or they have a
	 * result in the list's window. */
	readonly news: ReadonlySet<string>;
}

/** Whether a list folds `root`'s tree under Ended: `root` and every node
 * below it ended, and none of them is news. */
export function foldsAsEnded(
	relations: Pick<AgentRelations, "managedBy">,
	root: string,
	facts: EndedFoldFacts,
): boolean {
	return foldsWholeTree(relations, root, { takes: facts.ended, news: facts.news });
}
