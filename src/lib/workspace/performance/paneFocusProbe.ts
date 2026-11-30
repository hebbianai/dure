import type { DockviewApi, IDockviewPanel } from "dockview-react";
import { browserMessageTasks } from "@/lib/scheduling/messageTask";
import { schedulePostPaint } from "@/lib/scheduling/postPaint";
import { isTerminalPresentationPanel } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { WorkspacePaneFocusIntent } from "@/lib/workspace/performance/workspacePaneFocusIntent";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";

export interface PaneFocusProbeSpace {
	readonly desktopId: string;
	/** The Space is the one on screen. */
	readonly isActive: () => boolean;
	/** The Space is being torn down. */
	readonly isDisposing: () => boolean;
	/** Selection work for the active pane, timed as the handoff's commit. */
	readonly select: (panel: IDockviewPanel | undefined) => void;
}

function measureFocusHandoff(
	api: DockviewApi,
	panel: IDockviewPanel,
	space: PaneFocusProbeSpace,
): number {
	const sequence = workspacePerformance.beginPaneFocus(
		space.desktopId,
		panel.id,
		false,
	);
	globalThis.queueMicrotask(() =>
		workspacePerformance.markPaneFocusEventMicrotask(sequence),
	);
	browserMessageTasks().request(() =>
		workspacePerformance.markPaneFocusEventMessageTask(sequence),
	);
	window.setTimeout(
		() => workspacePerformance.markPaneFocusEventTask(sequence),
		0,
	);
	schedulePostPaint(
		window,
		() => {
			if (
				!space.isDisposing() &&
				space.isActive() &&
				api.activePanel?.id === panel.id
			) {
				workspacePerformance.markPaneFocusPaint(sequence);
			} else {
				workspacePerformance.abortPaneFocus(sequence);
			}
		},
		{ onFrame: () => workspacePerformance.markPaneFocusFrame(sequence) },
	);
	return sequence;
}

/**
 * Hands the active pane to `space.select` now and on every change, for as
 * long as the Dockview lives. A handoff between existing panes of the Space
 * on screen is measured from Dockview's event to the paint that follows.
 * Terminal panes measure their own handoff, and the first activation of a
 * newly added pane measures construction rather than focus, so neither is
 * measured here.
 */
export function installPaneFocusProbe(
	api: DockviewApi,
	space: PaneFocusProbeSpace,
): void {
	const intent = new WorkspacePaneFocusIntent(
		api.panels.map((panel) => panel.id),
		api.activePanel?.id,
	);
	api.onDidAddPanel((panel) => intent.noteAdded(panel.id));
	api.onDidRemovePanel((panel) => intent.noteRemoved(panel.id));
	api.onDidActivePanelChange(() => {
		const panel = api.activePanel ?? undefined;
		const sequence =
			space.isActive() &&
			panel &&
			intent.shouldMeasure(panel.id) &&
			!isTerminalPresentationPanel(panel)
				? measureFocusHandoff(api, panel, space)
				: undefined;
		space.select(panel);
		if (sequence !== undefined) {
			workspacePerformance.markPaneFocusCommit(sequence);
		}
	});
	space.select(api.activePanel ?? undefined);
}
