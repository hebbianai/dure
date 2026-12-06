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
	pickAutoSplit,
} from "@/lib/workspace/dock/gridPanePlacement";
import { restoreMaximizedPane } from "@/lib/workspace/pane/paneMaximize";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

/** The first worker opens the column to the right of the lead's group. Each
 * later worker splits the column's last group below while both halves stay
 * at least the minimum height; a group not measured yet is split too. Once
 * the column is full, the worker splits whichever of the column's groups
 * leaves the most readable halves — the Space-wide rule, kept inside the
 * column — and the newest group wins a tie, so start order holds where it
 * can. A worker never joins a group as a tab: a group is one pane, and its
 * header has room for that pane alone (#1294). `workerGroups` are in start
 * order. */
function pickWorkerColumnPlacement(
	leadGroupId: string,
	workerGroups: readonly PlacementCandidate[],
	minimumSize: PaneSize,
): GridSplitChoice {
	const last = workerGroups[workerGroups.length - 1];
	if (!last) return { referenceGroupId: leadGroupId, direction: "right" };
	const below: GridSplitChoice = {
		referenceGroupId: last.id,
		direction: "below",
	};
	const measured = Number.isFinite(last.height) && last.height > 0;
	if (!measured || last.height / 2 >= minimumSize.height) return below;
	return (
		pickAutoSplit([...workerGroups].reverse(), last.id, minimumSize) ?? below
	);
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
	// Each group once, ordered by its latest-started worker.
	const workerGroups = new Map<
		string,
		NonNullable<ReturnType<typeof gridGroupOf>>
	>();
	for (const memberId of relations.managedBy(leadId)) {
		if (memberId === worker.id) continue;
		const group = gridGroupOf(panelOf(memberId));
		if (!group || group.id === leadGroup.id) continue;
		workerGroups.delete(group.id);
		workerGroups.set(group.id, group);
	}
	// Measure the real layout, as autoSplitPosition does.
	restoreMaximizedPane(api);
	const choice = pickWorkerColumnPlacement(
		leadGroup.id,
		[...workerGroups.values()].map((group) => ({
			id: group.id,
			width: group.api.width,
			height: group.api.height,
		})),
		minimumSize,
	);
	return {
		referenceGroup: choice.referenceGroupId,
		direction: choice.direction,
	};
}
