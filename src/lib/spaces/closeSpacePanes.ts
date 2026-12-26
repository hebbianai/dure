import { hmux } from "@/lib/ipc";
import { asRecord } from "@/lib/payloadGuards";
import { isTerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import {
	normalizePersistedPaneDefinition,
	paneContentComponent,
} from "@/lib/workspace/layout/persistedPaneLayout";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { closePanelById } from "@/lib/workspace/pane/paneCloseCoordinator";

export interface PaneCloseTarget {
	desktopId: string;
	panelId: string;
	kind: string;
	component?: string;
	agentId?: string;
	hidden?: boolean;
	standalone?: boolean;
	sourceSessionId?: string;
	sourceWorkspaceId?: string;
}

/** Check inside the coordinator transaction. In particular, a conversion
 * between opening the menu and confirming must never stop the new agent. */
function stillMatches(item: PaneCloseTarget, raw: unknown) {
	const panel = asRecord(normalizePersistedPaneDefinition(item.panelId, raw));
	const component = paneContentComponent(panel);
	if (!component || (item.component && component !== item.component))
		return false;
	const params = asRecord(panel?.params);
	const binding = params?.binding;
	if (item.kind === "agent" || item.agentId) {
		return (
			component === "agent" &&
			agentIdFromPaneParameters(params) === item.agentId &&
			!(
				isTerminalPaneBindingV1(binding) &&
				binding.runtime === "hmux_standalone_v1"
			)
		);
	}
	if (component === "agent" || agentIdFromPaneParameters(params)) return false;
	if (!isTerminalPaneBindingV1(binding))
		return !item.standalone && !item.sourceSessionId;
	return (
		binding.sessionId === item.sourceSessionId &&
		binding.workspaceId === item.sourceWorkspaceId &&
		(!item.standalone ||
			(component === "terminal" &&
				binding.runtime === "hmux_standalone_v1" &&
				binding.source === "local"))
	);
}

async function closeView(item: PaneCloseTarget) {
	const { panelId, desktopId, agentId } = item;
	const agents = useHiddenPanes.getState();
	const files = useHiddenFilePanes.getState();
	const hidden = agentId ? agents.hidden[agentId] : files.hidden[panelId];
	if (
		item.hidden &&
		(hidden?.desktopId !== desktopId ||
			("paneId" in hidden && hidden.paneId !== panelId))
	)
		return false;

	// A second request can join an in-flight close. It must not terminate a
	// session if the coordinator never checked this request's expectation.
	let verified = false;
	const receipt = await closePanelById(panelId, desktopId, (raw) => {
		verified = stillMatches(item, raw);
		return verified;
	});
	// A hidden floating view may have only its restore record left.
	if (item.hidden) {
		if (agentId && useHiddenPanes.getState().hidden[agentId] === hidden)
			agents.clearHidden(agentId);
		if (!agentId && useHiddenFilePanes.getState().hidden[panelId] === hidden)
			files.clearHidden(panelId);
		return true;
	}
	if (!receipt || !verified) return false;
	// Only an explicit End terminal owns this extra step. A persisted close
	// alone never ends a program, and live departure may preserve it too.
	if (item.standalone && item.sourceSessionId && item.sourceWorkspaceId) {
		await hmux.terminateStandalone(
			item.sourceSessionId,
			item.sourceWorkspaceId,
		);
	}
	return true;
}

export async function closeSpacePanes(items: readonly PaneCloseTarget[]) {
	const failed: PaneCloseTarget[] = [];
	for (const item of items) {
		try {
			if (!(await closeView(item))) failed.push(item);
		} catch {
			failed.push(item);
		}
	}
	return { failed };
}
