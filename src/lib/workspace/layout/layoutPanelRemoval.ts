import { repairNestedGridGeometry } from "@/lib/workspace/layout/layoutGridGeometry";
import { recordOf } from "@/lib/workspace/layout/serializedLayoutJson";

function cleanGroupState(value: unknown, panelIds: ReadonlySet<string>): boolean {
	const group = recordOf(value);
	if (!group || !Array.isArray(group.views)) return true;
	const views = group.views as unknown[];
	const remainingViews = views.filter(
		(id) => typeof id !== "string" || !panelIds.has(id),
	);
	group.views = remainingViews;
	if (typeof group.activeView === "string" && panelIds.has(group.activeView)) {
		if (remainingViews.length > 0) {
			group.activeView = remainingViews[remainingViews.length - 1];
		} else {
			delete group.activeView;
		}
	}
	if (Array.isArray(group.tabGroups)) {
		group.tabGroups = group.tabGroups
			.map((entry) => {
				const tabGroup = recordOf(entry);
				if (!tabGroup || !Array.isArray(tabGroup.panelIds)) return entry;
				tabGroup.panelIds = tabGroup.panelIds.filter(
					(id) => typeof id !== "string" || !panelIds.has(id),
				);
				return tabGroup;
			})
			.filter((entry) => {
				const tabGroup = recordOf(entry);
				return (
					!tabGroup ||
					!Array.isArray(tabGroup.panelIds) ||
					tabGroup.panelIds.length > 0
				);
			});
	}
	return remainingViews.length > 0;
}

function cleanGridNode(
	nodeValue: unknown,
	panelIds: ReadonlySet<string>,
): boolean {
	const node = recordOf(nodeValue);
	if (!node) return true;
	if (node.type === "leaf") return cleanGroupState(node.data, panelIds);
	if (node.type !== "branch" || !Array.isArray(node.data)) return true;
	const children = (node.data as unknown[]).filter((child) =>
		cleanGridNode(child, panelIds),
	);
	node.data = children;
	return children.length > 0;
}

export function cleanNestedGrid(
	gridValue: unknown,
	panelIds: ReadonlySet<string>,
): boolean {
	const grid = recordOf(gridValue);
	const root = recordOf(grid?.root);
	if (!root) return true;
	if (root.type === "branch" && Array.isArray(root.data)) {
		const children = (root.data as unknown[]).filter((child) =>
			cleanGridNode(child, panelIds),
		);
		root.data = children;
		return children.length > 0;
	}
	return cleanGridNode(root, panelIds);
}

export function cleanFloatingGroups(
	value: unknown,
	panelIds: ReadonlySet<string>,
): unknown {
	if (!Array.isArray(value)) return value;
	return value.filter((entry) => {
		const group = recordOf(entry);
		if (!group) return true;
		if (group.grid) return cleanNestedGrid(group.grid, panelIds);
		return cleanGroupState(group.data, panelIds);
	});
}

export function repairFloatingGroupGeometry(value: unknown): void {
	if (!Array.isArray(value)) return;
	for (const entry of value) {
		const grid = recordOf(entry)?.grid;
		if (grid) repairNestedGridGeometry(grid);
	}
}

export function groupIdsIn(value: unknown, ids: Set<string>): void {
	if (Array.isArray(value)) {
		for (const entry of value) groupIdsIn(entry, ids);
		return;
	}
	const record = recordOf(value);
	if (!record) return;
	if (typeof record.id === "string" && Array.isArray(record.views)) {
		ids.add(record.id);
	}
	for (const entry of Object.values(record)) groupIdsIn(entry, ids);
}

/**
 * Remove panel definitions and every Dockview group reference while preserving
 * unrelated groups. The root remains a branch even when the layout becomes
 * empty, matching Dockview's serialized-layout contract.
 */
export function removePanelIdsFromLayout(
	layout: unknown,
	panelIds: ReadonlySet<string>,
): unknown {
	if (panelIds.size === 0) return layout;
	let next: Record<string, unknown>;
	try {
		next = JSON.parse(JSON.stringify(layout)) as Record<string, unknown>;
	} catch {
		return layout;
	}

	const panels = recordOf(next.panels);
	if (panels) {
		for (const id of panelIds) delete panels[id];
	}

	cleanNestedGrid(next.grid, panelIds);
	next.floatingGroups = cleanFloatingGroups(next.floatingGroups, panelIds);
	next.popoutGroups = cleanFloatingGroups(next.popoutGroups, panelIds);
	repairNestedGridGeometry(next.grid);
	repairFloatingGroupGeometry(next.floatingGroups);
	repairFloatingGroupGeometry(next.popoutGroups);

	const edgeGroups = recordOf(next.edgeGroups);
	if (edgeGroups) {
		for (const [position, edgeValue] of Object.entries(edgeGroups)) {
			const edge = recordOf(edgeValue);
			if (edge?.group && !cleanGroupState(edge.group, panelIds)) {
				delete edgeGroups[position];
			}
		}
	}

	if (typeof next.activeGroup === "string") {
		const groups = new Set<string>();
		groupIdsIn(next, groups);
		if (!groups.has(next.activeGroup)) delete next.activeGroup;
	}
	return next;
}
