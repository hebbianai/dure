import { fileDraftKey, fileTargetFromPane } from "@/lib/files/fileTarget";
import { asNonEmptyString, asRecord } from "@/lib/payloadGuards";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { terminalPaneHostId } from "@/lib/terminal/paneHostIdentity";
import { agentIdFromPane } from "@/lib/workspace/layout/agentPaneParameters";
import { isTerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";

/** A Dockview panel map is in insertion order. Walk split children and tab
 * views instead, then retain catalog-only entries from partial old layouts. */
export function orderedPaneSlots(
	desktopId: string,
	layout: unknown,
	activePanelId?: string | null,
) {
	const saved = asRecord(layout);
	const definitions = asRecord(saved?.panels);
	const panels = new Map(
		panelsFromLayout(layout).map((panel) => [panel.id, panel]),
	);
	const order = new Set<string>();
	function visit(node: unknown) {
		if (Array.isArray(node)) {
			for (const child of node) visit(child);
			return;
		}
		const record = asRecord(node);
		if (!record) return;
		for (const [key, value] of Object.entries(record)) {
			if ((key === "views" || key === "panelIds") && Array.isArray(value)) {
				for (const id of value) if (panels.has(id)) order.add(id);
			} else visit(value);
		}
	}
	visit(saved?.grid);
	visit(saved?.floatingGroups);
	visit(saved?.popoutGroups);
	visit(saved?.edgeGroups);
	for (const id of panels.keys()) order.add(id);
	return [...order].map((panelId) => {
		const panel = panels.get(panelId)!;
		const { params, component } = panel;
		const file = fileTargetFromPane(panel);
		const binding = isTerminalPaneBindingV1(params.binding)
			? params.binding
			: undefined;
		return {
			desktopId,
			panelId,
			component,
			focused:
				activePanelId === undefined ? undefined : activePanelId === panelId,
			agentId: agentIdFromPane(panel),
			fileKey: file && fileDraftKey(file),
			title: asNonEmptyString(asRecord(definitions?.[panelId])?.title),
			path: asNonEmptyString(params.path),
			cwd: asNonEmptyString(params.cwd),
			projectId: asNonEmptyString(params.projectId),
			reviewAgentId:
				component === "diff" ? asNonEmptyString(params.agentId) : undefined,
			hostId: terminalPaneHostId(params),
			branch: asNonEmptyString(params.branch),
			standalone:
				component === "terminal" &&
				binding?.runtime === "hmux_standalone_v1" &&
				binding.source === "local",
			sessionId: binding?.sessionId,
			workspaceId: binding?.workspaceId,
		};
	});
}
export type PaneSlot = ReturnType<typeof orderedPaneSlots>[number];
