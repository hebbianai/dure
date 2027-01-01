/**
 * Catalog and single resolver for agent pane-toolbar control visibility.
 *
 * A control must belong to this surface. Attention can then override a
 * manual hide, for example while the agent skips approvals.
 */

export type AgentToolbarControlId =
	| "account"
	| "launch-model"
	| "launch-effort"
	| "launch-permissions"
	| "view-switch"
	| "project-move"
	| "diff-window"
	| "source-control-window"
	| "conversation-history";

export type AgentToolbarSurface = "pane" | "large_window";

/** How the large window offers a control, or why it does not. */
type AgentToolbarLargeWindowRule =
	| {
			readonly offered: true;
			/** `source_pane`: runs in the source pane's window over the bridge.
			 * `local`: needs no pane; it runs wherever the toolbar is. */
			readonly runs: "source_pane" | "local";
	  }
	| { readonly offered: false; readonly reason: string };

export interface AgentToolbarControlDescriptorV1 {
	readonly id: AgentToolbarControlId;
	/** i18n key for a short neutral control name (hide menu, restore list). */
	readonly labelKey: string;
	readonly largeWindowOnly?: boolean;
	readonly largeWindow: AgentToolbarLargeWindowRule;
}

// The source pane owns the launch selection: the large window renders the
// presentation the pane publishes and runs each pill command in its window.
const LAUNCH_SELECTION_FROM_SOURCE_PANE: AgentToolbarLargeWindowRule = {
	offered: true,
	runs: "source_pane",
};

export const AGENT_TOOLBAR_CONTROLS: readonly AgentToolbarControlDescriptorV1[] =
	[
		{
			id: "view-switch",
			labelKey: "agents.runtime.viewLabel",
			largeWindow: { offered: true, runs: "source_pane" },
		},
		{
			id: "project-move",
			largeWindowOnly: true,
			labelKey: "agents.projectMove.title",
			largeWindow: { offered: true, runs: "source_pane" },
		},
		{
			id: "diff-window",
			labelKey: "panels.agent.toolbar.control.diffWindow",
			// Opens the Agent's own diff window; no pane is involved.
			largeWindow: { offered: true, runs: "local" },
		},
		{
			id: "source-control-window",
			labelKey: "panels.agent.toolbar.control.sourceControlWindow",
			largeWindow: { offered: true, runs: "local" },
		},
		{
			id: "conversation-history",
			labelKey: "panels.agent.toolbar.control.conversationHistory",
			largeWindow: {
				offered: false,
				reason:
					"Opening or replacing a conversation places panes in the source window's Dockview and has no bridge command yet.",
			},
		},
		{
			id: "account",
			labelKey: "common.paneAccount",
			largeWindow: { offered: true, runs: "source_pane" },
		},
		// #1977: choosing the model and effort is a core action in every mode.
		{
			id: "launch-model",
			labelKey: "agents.chat.modelLabel",
			largeWindow: LAUNCH_SELECTION_FROM_SOURCE_PANE,
		},
		{
			id: "launch-effort",
			labelKey: "agents.chat.effortLabel",
			largeWindow: LAUNCH_SELECTION_FROM_SOURCE_PANE,
		},
		{
			id: "launch-permissions",
			labelKey: "agents.chat.permissionLabel",
			largeWindow: LAUNCH_SELECTION_FROM_SOURCE_PANE,
		},
	];

const CONTROLS_BY_ID = new Map(
	AGENT_TOOLBAR_CONTROLS.map((control) => [control.id, control]),
);

export interface AgentToolbarVisibilityPrefsV1 {
	readonly hiddenToolbarControls?: readonly string[];
	/** The surface rendering the toolbar; a pane when omitted. */
	readonly surface?: AgentToolbarSurface;
}

/** Whether a surface offers a control at all, before hide preferences. */
export function agentToolbarControlOffered(
	id: AgentToolbarControlId,
	surface: AgentToolbarSurface,
): boolean {
	const control = CONTROLS_BY_ID.get(id);
	return surface === "pane" ? !control?.largeWindowOnly : control?.largeWindow.offered === true;
}

export interface AgentToolbarControlSignals {
	mustShow?: boolean;
}

export function agentToolbarControlVisible(
	id: AgentToolbarControlId,
	prefs: AgentToolbarVisibilityPrefsV1,
	signals: AgentToolbarControlSignals = {},
): boolean {
	if (!agentToolbarControlOffered(id, prefs.surface ?? "pane")) return false;
	if (signals.mustShow === true) return true;
	return !prefs.hiddenToolbarControls?.includes(id);
}

/** Descriptors for the explicitly hidden controls, in catalog order — the
 * settings restore list. Unknown persisted ids are inert and not listed. */
export function hiddenAgentToolbarControlDescriptors(
	prefs: Pick<AgentToolbarVisibilityPrefsV1, "hiddenToolbarControls">,
): readonly AgentToolbarControlDescriptorV1[] {
	const hidden = prefs.hiddenToolbarControls;
	if (!hidden || hidden.length === 0) return [];
	return AGENT_TOOLBAR_CONTROLS.filter((control) =>
		hidden.includes(control.id),
	);
}

/** The hidden list with one control restored (entry deleted, order kept). */
export function withAgentToolbarControlRestored(
	hidden: readonly string[] | undefined,
	id: AgentToolbarControlId,
): string[] {
	return (hidden ?? []).filter((entry) => entry !== id);
}

/** The hidden list with one control hidden (idempotent). */
export function withAgentToolbarControlHidden(
	hidden: readonly string[] | undefined,
	id: AgentToolbarControlId,
): string[] {
	const current = hidden ?? [];
	return current.includes(id) ? [...current] : [...current, id];
}
