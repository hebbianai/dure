import { agentPaneLineageParameter } from "@/lib/terminal/paneBindingLineage";
import { removePanelIdsFromLayout } from "@/lib/workspace/layout/layoutPanelRemoval";
import {
	type AgentPaneParameters,
	agentIdFromAgentPanelId,
	agentIdFromPaneParameters,
} from "./agentPaneParameters";

/** Dockview panel components that have been retired and must be stripped from
 * saved layouts before deserialization so `fromJSON` never hits an unknown
 * component. */
const RETIRED_PANE_COMPONENTS = new Set([
	"github",
	"githubissue",
	"githubWorkspace",
	"githubIssue",
]);

type UnknownRecord = Record<string, unknown>;

function record(value: unknown): UnknownRecord | null {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as UnknownRecord)
		: null;
}

/** Read current content at the layout boundary, never from an identity's spelling. */
export function paneContentComponent(value: unknown): string | undefined {
	const panel = record(value);
	return typeof panel?.contentComponent === "string"
		? panel.contentComponent
		: typeof panel?.component === "string"
			? panel.component
			: undefined;
}

/** Dockview's serialized `panels` entry names its view `contentComponent`;
 * `addPanel` options spell the same thing `component`. An entry written with
 * the latter deserializes as the "unknown" component, and `fromJSON` then
 * clears every pane of the Space. The normal form therefore never carries
 * `component`: it becomes `contentComponent` in place when that key is
 * missing, and is dropped otherwise. */
function serializedPanel(panel: UnknownRecord): UnknownRecord {
	if (!("component" in panel)) return panel;
	const rename =
		typeof panel.contentComponent !== "string" &&
		typeof panel.component === "string";
	return Object.fromEntries(
		Object.entries(panel).flatMap(([key, value]) => {
			if (key !== "component") return [[key, value]];
			return rename ? [["contentComponent", value]] : [];
		}),
	);
}

/** Decode one saved definition before its references enter a projection.
 * Mounted pane readers never perform this historical interpretation. */
export function normalizePersistedPaneDefinition(
	panelId: string,
	value: unknown,
): unknown {
	const stored = record(value);
	if (!stored) return value;
	let panel = serializedPanel(stored);
	const component = paneContentComponent(panel);
	if (component === "agent") {
		const params = record(panel.params);
		const agentId =
			params && "agentRef" in params
				? agentIdFromPaneParameters(params)
				: agentIdFromAgentPanelId(panelId);
		const ref = record(params?.agentRef);
		const normalizedRef = agentId
			? ref?.agentId === agentId && Object.keys(ref).length === 1
			: params?.agentRef === null;
		// Beside its reference, an Agent pane keeps only the Sessions it showed
		// as a shell, entry by entry as the lineage owner reads them.
		const lineage = agentId
			? agentPaneLineageParameter(params ?? {}, agentId)
			: {};
		const normalizedLineage =
			JSON.stringify(params?.bindingLineage) ===
			JSON.stringify(lineage.bindingLineage);
		if (
			!params ||
			Object.keys(params).length !== 1 + Object.keys(lineage).length ||
			!normalizedRef ||
			!normalizedLineage
		) {
			const next: AgentPaneParameters = {
				agentRef: agentId ? { agentId } : null,
				...lineage,
			};
			panel = { ...panel, params: next };
		}
	} else if (component === "browser" && panelId === "browser:main") {
		const params = record(panel.params) ?? {};
		if (!("browserPurpose" in params)) {
			panel = { ...panel, params: { ...params, browserPurpose: "workspace" } };
		}
	}
	return panel;
}

type PaneDefinitionMap = (panelId: string, value: unknown) => unknown;

/** A layout with each saved pane definition passed through `map`. A layout
 * whose definitions all come back unchanged is returned as it was. */
function mapPaneDefinitions(layout: unknown, map: PaneDefinitionMap): unknown {
	const candidate = record(layout);
	const panels = record(candidate?.panels);
	if (!candidate || !panels) return layout;
	let nextPanels: UnknownRecord | undefined;
	for (const [panelId, value] of Object.entries(panels)) {
		const panel = map(panelId, value);
		if (panel === value) continue;
		nextPanels ??= { ...panels };
		nextPanels[panelId] = panel;
	}
	return nextPanels ? { ...candidate, panels: nextPanels } : layout;
}

function mapLayouts(
	layouts: Readonly<Record<string, unknown>>,
	map: (layout: unknown) => unknown,
): Record<string, unknown> {
	let next: Record<string, unknown> | undefined;
	for (const [spaceId, layout] of Object.entries(layouts)) {
		const mapped = map(layout);
		if (mapped === layout) continue;
		next ??= { ...layouts };
		next[spaceId] = mapped;
	}
	return next ?? (layouts as Record<string, unknown>);
}

/** Every Space's saved layout with each pane definition passed through `map`,
 * for a reading of saved state that needs more than one definition holds. */
export function mapPersistedPaneDefinitions(
	layouts: Readonly<Record<string, unknown>>,
	map: PaneDefinitionMap,
): Record<string, unknown> {
	return mapLayouts(layouts, (layout) => mapPaneDefinitions(layout, map));
}

/** Drop persisted panels whose Dockview component has been retired, pruning
 * any groups that become empty. Returns `layout` itself when nothing is
 * retired. */
export function withoutRetiredPanePanels<Layout>(layout: Layout): Layout {
	const candidate = record(layout);
	const panels = record(candidate?.panels);
	if (!candidate || !panels) return layout;
	const retiredIds = new Set<string>();
	for (const [panelId, value] of Object.entries(panels)) {
		const component = paneContentComponent(value);
		if (component && RETIRED_PANE_COMPONENTS.has(component)) {
			retiredIds.add(panelId);
		}
	}
	if (retiredIds.size === 0) return layout;
	return removePanelIdsFromLayout(layout, retiredIds) as Layout;
}

/** Normalize saved content references without changing pane identity.
 * Agent runtime authority stays in its registry, not copied view parameters. */
export function normalizePersistedPaneLayout(layout: unknown): unknown {
	return mapPaneDefinitions(
		withoutMaximizedPane(withoutRetiredPanePanels(layout)),
		normalizePersistedPaneDefinition,
	);
}

/** A maximized pane is presentation only (#392). Dockview serializes it as
 * `grid.maximizedNode`; a saved layout drops it so a reload opens normally.
 * Dockview writes the grid's own visibility as if restored, so nothing else
 * changes. Returns `layout` itself when nothing is maximized. */
export function withoutMaximizedPane<Layout>(layout: Layout): Layout {
	const candidate = record(layout);
	const grid = record(candidate?.grid);
	if (!candidate || !grid || !("maximizedNode" in grid)) return layout;
	const { maximizedNode: _presentation, ...restored } = grid;
	return { ...candidate, grid: restored } as Layout;
}

export function normalizePersistedPaneLayouts(
	layouts: Readonly<Record<string, unknown>>,
): Record<string, unknown> {
	return mapLayouts(layouts, normalizePersistedPaneLayout);
}
