// A lead's new worker panes stack in a column to the lead's right, in start
// order. The lead is an Agent's pane or a plain shell pane. Only the new
// pane's position is chosen: existing panes keep their place (design/SOUL.md:
// nothing rearranges silently).
import type { DockviewApi, IDockviewPanel } from "dockview-react";
import type { RunParentedAgent } from "@/lib/agents/agentRunParent";
import {
	type AgentRelationFacts,
	agentRelationsOf,
} from "@/lib/agents/relations/agentRelationFacts";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import {
	type GridSplitChoice,
	type PaneSize,
	type PlacementCandidate,
	readableSplit,
} from "@/lib/workspace/dock/gridPanePlacement";
import { restoreMaximizedPane } from "@/lib/workspace/pane/paneMaximize";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

/** The first worker opens the column to the right of the lead's group. Each
 * later worker splits the column's last group: below while both halves stay
 * readable, otherwise in the direction that leaves the more readable halves.
 * A worker never joins a group as a tab: a group is one pane, and its header
 * has room for that pane alone (#1294). A group not measured yet is split
 * below. */
function pickWorkerColumnPlacement(
	leadGroupId: string,
	lastWorkerGroup: PlacementCandidate | undefined,
	minimumSize: PaneSize,
): GridSplitChoice {
	if (!lastWorkerGroup) {
		return { referenceGroupId: leadGroupId, direction: "right" };
	}
	return {
		referenceGroupId: lastWorkerGroup.id,
		direction: readableSplit(lastWorkerGroup, ["below", "right"], minimumSize)
			.direction,
	};
}

function gridGroupOf(panel: IDockviewPanel | undefined) {
	const group = panel?.group;
	return group?.api.location.type === "grid" && group.api.isVisible !== false
		? group
		: undefined;
}

/** The pane of a relation node in this Space: an Agent's pane, or a pane
 * here that shows a shell node's Session. */
function relationNodePanel(
	api: DockviewApi,
	desktopId: string,
	shells: AgentRelationFacts["shells"],
): (key: string) => IDockviewPanel | undefined {
	return (key) => {
		const shell = shells.byKey.get(key);
		if (!shell) return findAgentPanel(api, key);
		const pane = shell.panes.find((candidate) => candidate.desktopId === desktopId);
		return pane ? api.getPanel(pane.key) : undefined;
	};
}

/** Where a new pane for `worker` goes when its lead — its display manager —
 * has a pane in this grid: beside the lead, after the lead's latest-started
 * worker that has a grid pane here (store order is start order). Undefined
 * when the Agent has no manager or its lead has no pane here, so the caller
 * keeps its own placement; a worker is never sent to an unrelated group. */
export function workerColumnPosition(
	api: DockviewApi,
	desktopId: string,
	worker: RunParentedAgent,
	facts: AgentRelationFacts,
	minimumSize: PaneSize,
): PanelPosition | undefined {
	// A worker not registered yet starts after every Agent there is.
	const relations = agentRelationsOf(
		facts.agents.some((agent) => agent.id === worker.id)
			? facts
			: { ...facts, agents: [...facts.agents, worker] },
	);
	const leadId = relations.managerOf(worker.id);
	if (leadId === undefined) return undefined;
	const panelOf = relationNodePanel(api, desktopId, facts.shells);
	const leadGroup = gridGroupOf(panelOf(leadId));
	if (!leadGroup) return undefined;
	let lastWorkerGroup: ReturnType<typeof gridGroupOf>;
	for (const memberId of relations.managedBy(leadId)) {
		if (memberId === worker.id) continue;
		const group = gridGroupOf(panelOf(memberId));
		if (group && group.id !== leadGroup.id) lastWorkerGroup = group;
	}
	// Measure the real layout, as autoSplitPosition does.
	restoreMaximizedPane(api);
	const choice = pickWorkerColumnPlacement(
		leadGroup.id,
		lastWorkerGroup && {
			id: lastWorkerGroup.id,
			width: lastWorkerGroup.api.width,
			height: lastWorkerGroup.api.height,
		},
		minimumSize,
	);
	return {
		referenceGroup: choice.referenceGroupId,
		direction: choice.direction,
	};
}
