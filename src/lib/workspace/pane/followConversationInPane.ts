import type { DockviewApi, IDockviewPanel } from "dockview-react";
import {
	mountedDockviewEntries,
	registeredDesktopIdFor,
} from "@/lib/workspace/dock/dockRegistry";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import type { AgentPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";

/** Shows `agentId` in the pane that showed `endedAgentId`, whose conversation
 * it continues. Only the pane's reference changes: its place, its size, the
 * focus and whether it is hidden stay. An Agent has one pane, so one that is open elsewhere is not
 * shown twice. Returns whether the pane shows it now. */
export function followConversationInPane({
	api,
	panelApi,
	endedAgentId,
	agentId,
}: {
	api: DockviewApi;
	panelApi: Pick<IDockviewPanel["api"], "id" | "updateParameters">;
	endedAgentId: string;
	agentId: string;
}): boolean {
	const desktopId = registeredDesktopIdFor(api);
	if (
		!desktopId ||
		agentId in useHiddenPanes.getState().hidden ||
		agentPaneLocations(
			useStore.getState().layouts,
			mountedDockviewEntries(),
		).some((location) => location.agentId === agentId)
	) {
		return false;
	}
	commitExplicitDockviewMutation({
		desktopId,
		api,
		mutate: () =>
			panelApi.updateParameters({
				agentRef: { agentId },
			} satisfies AgentPaneParameters),
		targetChangedError: () =>
			new PaneCommandError(
				"pane_changed",
				`desktop ${desktopId} changed while ${panelApi.id} followed its conversation`,
			),
	});
	const panes = useHiddenPanes.getState();
	if (panes.hidden[endedAgentId]?.paneId === panelApi.id) {
		panes.followHidden(endedAgentId, agentId);
	}
	return true;
}
