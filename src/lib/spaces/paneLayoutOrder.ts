import type { Agent } from "@/types";
import { fileDraftKey, fileTargetFromPane } from "@/lib/files/fileTarget";
import { asNonEmptyString, asRecord } from "@/lib/payloadGuards";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { sessionKindExecutionProfile } from "@/lib/terminal/sessionKindExecutionProfile";
import { terminalPaneHostId } from "@/lib/terminal/paneHostIdentity";
import { agentIdFromPane } from "@/lib/workspace/layout/agentPaneParameters";
import { isHmuxLocalShellBinding } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import {
	isTerminalPaneBindingV1,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";

/** A managed shell is a free terminal only in the local shell workspace.
 * A converted agent can keep that workspace, so require terminal content. */
export function localShellRuntime(
	component: string | undefined,
	binding: TerminalPaneBindingV1 | undefined,
) {
	if (component !== "terminal" || binding?.source !== "local") return;
	if (
		binding.runtime === "hmux_standalone_v1" ||
		isHmuxLocalShellBinding(binding, component)
	)
		return binding.runtime;
}

/** The agent registration can arrive before the terminal is replaced in Dockview. */
export function shellHasAgent(
	agents: readonly Agent[],
	sessionId: string | undefined,
	workspaceId: string | undefined,
) {
	return (
		!!sessionId &&
		agents.some((agent) => {
			const binding = agent.runtimeBinding;
			if (!binding)
				return (
					agent.sessionId === sessionId &&
					sessionKindExecutionProfile(agent.sessionKind)?.transport !== "ssh"
				);
			return (
				binding.source === "local" &&
				binding.sessionId === sessionId &&
				binding.workspaceId === workspaceId
			);
		})
	);
}

/** Follow the split tree and tabs before catalog-only entries in partial layouts. */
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
			localShellRuntime: localShellRuntime(component, binding),
			sourceEpoch:
				binding?.runtime === "hmux_managed_v1"
					? binding.stopFence?.terminalEpoch
					: undefined,
			sessionId: binding?.sessionId,
			workspaceId: binding?.workspaceId,
		};
	});
}
export type PaneSlot = ReturnType<typeof orderedPaneSlots>[number];
