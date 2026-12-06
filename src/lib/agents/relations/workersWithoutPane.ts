// Which of a lead's workers have no pane in a Space: the ones its worker
// column had no readable cell for (#1304), or whose pane a person closed. A
// worker that exited is done and is not counted, unless a person is needed
// for it. Pure; the pane lookup, the display states and the needs-person map
// are the caller's.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { ShellRelationNodeIndex } from "@/lib/agents/relations/shellRelationNodes";

/** The relation node a pane stands for: its Agent, or the shell node a
 * plain shell pane shows. */
export function paneRelationKey(
	shells: ShellRelationNodeIndex,
	pane: {
		readonly desktopId: string;
		readonly panelId: string;
		readonly agentId?: string;
	},
): string | undefined {
	if (pane.agentId !== undefined) return pane.agentId;
	return shells.nodes.find((node) =>
		node.panes.some(
			(shown) =>
				shown.key === pane.panelId && shown.desktopId === pane.desktopId,
		),
	)?.key;
}

/** How many workers have no pane, and how many of those a person is needed
 * for: an approval, an answer, a sign-in, an error or an unexpected exit. */
export interface WorkersWithoutPane {
	readonly count: number;
	readonly needsPerson: number;
}

export function workersWithoutPane(
	workers: readonly string[],
	hasPane: (agentId: string) => boolean,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	needsPerson: NeedsPersonMap,
): WorkersWithoutPane {
	let count = 0;
	let needed = 0;
	for (const agentId of workers) {
		const needs = needsPerson.has(agentId);
		if (hasPane(agentId) || (displayStates[agentId] === "exited" && !needs)) {
			continue;
		}
		count += 1;
		if (needs) needed += 1;
	}
	return { count, needsPerson: needed };
}
