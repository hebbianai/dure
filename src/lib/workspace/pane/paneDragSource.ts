import { getCurrentWindow } from "@tauri-apps/api/window";
import type { DockviewApi } from "dockview-react";
import { setDragState } from "@/lib/workspace/pane/paneDragState";
import { armPaneTearOut } from "@/lib/workspace/pane/paneTearOut";
import {
	createPaneTransferPayload,
	PANE_TRANSFER_MIME,
	serializePaneTransferPayload,
} from "@/lib/workspace/pane/paneWindowTransfer";

export interface PaneDragSourceSpace {
	readonly desktopId: string;
	/** Save the Space's layout now. */
	readonly saveLayout: () => void;
}

/**
 * A pane dragged from this Space can land on another Space's tab, in another
 * window, or outside every window, where it tears out into its own window.
 * For as long as the Dockview lives, each pane drag start:
 * - saves the layout, because the target window reads the pane's definition
 *   from durable state and the pointer can leave this WebView at once;
 * - swaps Dockview's empty text/plain for the transfer payload. Finder takes
 *   that flavor, leaves a "clipping" file on the desktop and turns the drop
 *   effect into copy, which also blocks tear-out; Dockview still needs drag
 *   data for the drag to start;
 * - records the dragged pane for Space tabs and arms tear-out.
 */
export function installPaneDragSource(
	api: DockviewApi,
	space: PaneDragSourceSpace,
): void {
	api.onWillDragPanel((event) => {
		const panelId = event.panel.id;
		space.saveLayout();
		const transfer = createPaneTransferPayload({
			panelId,
			fromDesktopId: space.desktopId,
			sourceWindowLabel: getCurrentWindow().label,
		});
		const nativeEvent: Event | undefined = event.nativeEvent;
		const dataTransfer =
			nativeEvent instanceof DragEvent ? nativeEvent.dataTransfer : null;
		if (dataTransfer) {
			dataTransfer.clearData("text/plain");
			dataTransfer.setData(
				PANE_TRANSFER_MIME,
				serializePaneTransferPayload(transfer),
			);
		}
		setDragState({ panelId, fromDesktopId: space.desktopId });
		armPaneTearOut(transfer);
	});
}
