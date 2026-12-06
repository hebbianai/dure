// A lead's worker panes form a column to the lead's right, laid out as the
// balanced grid workerGrid.ts decides, filled in start order row by row. The
// lead is an Agent's pane or a plain shell pane. The column is laid out again
// whenever one of its workers' panes opens or closes; panes outside it keep
// their place. A worker never shares a group with another pane: a group is
// one pane, and its header has room for that pane alone (#1294). A Run
// presentation may ask for readable cells only: once the next grid step would
// cut the column's cells below the floor, its new worker gets no pane (#1304).
import type {
	DockviewApi,
	DockviewGroupPanel,
	IDockviewPanel,
} from "dockview-react";
import type { RunParentedAgent } from "@/lib/agents/agentRunParent";
import {
	type AgentRelationFacts,
	agentRelationsOf,
} from "@/lib/agents/relations/agentRelationFacts";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import {
	type PaneSize,
	workerColumnHasRoom,
	workerColumnSize,
	workerGridRows,
} from "@/lib/workspace/dock/workerGrid";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { restoreMaximizedPane } from "@/lib/workspace/pane/paneMaximize";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import {
	applyPaneRowSizes,
	capturePaneGrid,
} from "@/lib/workspace/pane/panePreservedSizes";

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
		const pane = shell.panes.find(
			(candidate) => candidate.desktopId === desktopId,
		);
		return pane ? api.getPanel(pane.key) : undefined;
	};
}

/** How a new worker pane joins its lead's column: `"always"` takes a cell
 * however small, as an explicit open does; `"readable"` leaves the worker
 * without a pane once the column has no readable cell left for it. */
export type WorkerColumnAdmission = "always" | "readable";

/** The answer for a new worker its lead's column has no readable cell left
 * for: the worker runs on without a pane here. */
export const WORKER_COLUMN_FULL = { unplaced: "worker_column_full" } as const;
export type WorkerPaneUnplaced = typeof WORKER_COLUMN_FULL;

interface WorkerColumn {
	readonly leadGroup: DockviewGroupPanel;
	/** The grid panes of the lead's workers here, in start order (store
	 * order). */
	readonly panels: readonly IDockviewPanel[];
}

/** The column of the lead that manages `worker`, when that lead has a grid
 * pane in this Space. A worker not registered yet starts after every Agent
 * there is. */
function workerColumnOf(
	api: DockviewApi,
	desktopId: string,
	worker: RunParentedAgent,
	facts: AgentRelationFacts,
): WorkerColumn | undefined {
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
	const panels = relations.managedBy(leadId).flatMap((memberId) => {
		const panel = panelOf(memberId);
		const group = gridGroupOf(panel);
		return panel && group && group.id !== leadGroup.id ? [panel] : [];
	});
	return { leadGroup, panels };
}

function paneSize(group: DockviewGroupPanel): PaneSize {
	return { width: group.width, height: group.height };
}

/** The room the column's next worker shares: the column's cells, or for the
 * first worker the half of the lead's pane it splits off. */
function workerColumnRoom({ leadGroup, panels }: WorkerColumn): PaneSize {
	if (panels.length === 0) {
		const lead = paneSize(leadGroup);
		return { width: lead.width / 2, height: lead.height };
	}
	return workerColumnSize(
		workerGridRows(panels).map((row) =>
			row.map(({ group }) => paneSize(group)),
		),
	);
}

/** Whether `worker`'s new pane would join its lead's column here although the
 * column has no readable cell left for it. A worker without a column here
 * never fills one: its pane goes wherever the caller places it. */
export function workerColumnIsFull(
	api: DockviewApi,
	desktopId: string,
	worker: RunParentedAgent,
	facts: AgentRelationFacts,
): boolean {
	const column = workerColumnOf(api, desktopId, worker, facts);
	return (
		column !== undefined &&
		!workerColumnHasRoom(column.panels.length, workerColumnRoom(column))
	);
}

/** Give each pane of one splitview the same share of it. The splitview is the
 * one whose children start with exactly `groupIds`, in that order. */
function shareEvenly(
	api: DockviewApi,
	groupIds: readonly string[],
	vertical: boolean,
): void {
	if (groupIds.length < 2) return;
	const row = capturePaneGrid(api).rows.find(
		(candidate) =>
			candidate.vertical === vertical &&
			candidate.order.length === groupIds.length &&
			candidate.order.every((id, index) => id === groupIds[index]),
	);
	if (!row) return;
	const total = groupIds.reduce(
		(sum, id) => sum + (row.sizes.get(id) ?? Number.NaN),
		0,
	);
	if (!Number.isFinite(total) || total <= 0) return;
	applyPaneRowSizes(
		api,
		row,
		groupIds
			.slice(0, -1)
			.map((id) => ({ id, size: Math.floor(total / groupIds.length) })),
	);
}

/** Lay the column out as the worker grid, where its latest worker is. Every
 * pane is first gathered into that worker's group, so Dockview hands the
 * emptied groups' room to their neighbours and the column becomes one cell.
 * The row heads then go down that cell and each row fills to the right; the
 * first worker stays in the gathered group, top left. The active pane stays
 * active. */
function arrangeWorkerColumn(
	api: DockviewApi,
	panels: readonly IDockviewPanel[],
): void {
	const latest = panels[panels.length - 1];
	if (!latest || panels.length < 2) return;
	const active = api.activePanel;
	const move = (
		panel: IDockviewPanel,
		group: DockviewGroupPanel,
		position: "center" | "bottom" | "right",
	) => panel.api.moveTo({ group, position, skipSetActive: true });
	const home = latest.group;
	for (const panel of panels) {
		if (panel.group !== home) move(panel, home, "center");
	}
	const rows = workerGridRows(panels);
	for (const [index, row] of rows.entries()) {
		if (index > 0) move(row[0], rows[index - 1][0].group, "bottom");
	}
	for (const row of rows) {
		for (const [index, panel] of row.entries()) {
			if (index > 0) move(panel, row[index - 1].group, "right");
		}
	}
	shareEvenly(
		api,
		rows.map((row) => row[0].group.id),
		true,
	);
	for (const row of rows) {
		shareEvenly(
			api,
			row.map((panel) => panel.group.id),
			false,
		);
	}
	if (active && api.activePanel !== active) active.api.setActive();
}

/** Open `worker`'s new pane in its lead's column, when the lead — its display
 * manager — has a grid pane in this Space: the first worker opens to the
 * right of the lead, and every later one lays the column out again with the
 * newcomer last. `add` places the pane at a position. Undefined when the
 * Agent has no manager or its lead has no pane here, so the caller keeps its
 * own placement; a worker is never sent to an unrelated group. */
export function openWorkerPane(
	api: DockviewApi,
	desktopId: string,
	worker: RunParentedAgent,
	facts: AgentRelationFacts,
	add: (position: PanelPosition) => IDockviewPanel,
): IDockviewPanel | undefined {
	const column = workerColumnOf(api, desktopId, worker, facts);
	if (!column) return undefined;
	restoreMaximizedPane(api);
	const latest = column.panels[column.panels.length - 1];
	const panel = add(
		latest
			? { referenceGroup: latest.group.id, direction: "within" }
			: { referenceGroup: column.leadGroup.id, direction: "right" },
	);
	if (latest) {
		arrangeWorkerColumn(
			api,
			workerColumnOf(api, desktopId, worker, facts)?.panels ?? [],
		);
	}
	return panel;
}

/** Lay `worker`'s lead's column out again after `worker`'s pane closed, for
 * the workers whose panes are still there, and commit that layout. */
export function rearrangeWorkerColumn(
	desktopId: string,
	api: DockviewApi,
	worker: RunParentedAgent,
	facts: AgentRelationFacts,
): void {
	const column = workerColumnOf(api, desktopId, worker, facts);
	if (!column || column.panels.length < 2) return;
	commitExplicitDockviewMutation({
		desktopId,
		api,
		mutate: () => {
			restoreMaximizedPane(api);
			arrangeWorkerColumn(api, column.panels);
		},
		targetChangedError: () =>
			new PaneCommandError(
				"pane_changed",
				`desktop ${desktopId} changed while laying out a worker column`,
			),
	});
}
