import { wakeRestingSpace } from "@/lib/workspace/desktop/spacesRest";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";

/** Gives the terminal of a pane in a resting Space back for a while. False
 * when that brings the pane none: its Space doesn't rest, or the pane is a tab
 * behind another. */
export function wakePaneSpace(paneId: string): boolean {
	for (const [spaceId, dockview] of mountedDockviewEntries()) {
		const panel = dockview.getPanel(paneId);
		if (panel) return panel.api.isVisible && wakeRestingSpace(spaceId);
	}
	return false;
}
