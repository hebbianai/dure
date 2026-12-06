// Which of a lead's workers have no pane in a Space: the ones its worker
// column had no readable cell for (#1304), or whose pane a person closed. A
// worker that exited is done and is not counted. Pure; the pane lookup and
// the display states are the caller's.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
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

/** The workers, in start order, that are not exited and have no pane. */
export function workersWithoutPane(
	workers: readonly string[],
	hasPane: (agentId: string) => boolean,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
): string[] {
	return workers.filter(
		(agentId) => displayStates[agentId] !== "exited" && !hasPane(agentId),
	);
}
