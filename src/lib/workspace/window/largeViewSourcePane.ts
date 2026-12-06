import type { DockviewApi } from "dockview-react";
import { requestDesktopPrewarm } from "@/lib/workspace/desktop/desktopPrewarm";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import {
	focusPanelContent,
	navigateToPanel,
} from "@/lib/workspace/dock/panelFocusHandoff";
import { shownSpaceId } from "@/lib/workspace/pane/paneCommandSpace";
import { isDurablePaneOwned } from "@/lib/workspace/pane/paneOwnership";
import { restorePanePreservingLayout } from "@/lib/workspace/pane/paneVisibility";
import { useStore } from "@/store";
import type { LargeViewSourcePaneTarget } from "./largeViewReturnSourceCoordinator";

/** The exact source pane's mounted Dockview after confirming its current
 * ownership: undefined while its Space is not mounted, null when the durable
 * layout or the mounted Dockview no longer holds the pane. */
function sourcePaneDockview(
	target: LargeViewSourcePaneTarget,
): DockviewApi | undefined | null {
	if (!isDurablePaneOwned(target)) return null;
	const dockview = getDockview(target.desktopId);
	return dockview && !dockview.getPanel(target.panelId) ? null : dockview;
}

/** Goes to one exact source pane, switching to its Space. */
export function activateLargeViewSourcePane(
	target: LargeViewSourcePaneTarget,
): boolean {
	const dockview = sourcePaneDockview(target);
	if (dockview === null) return false;
	const alreadyActive = useStore.getState().activeSpaceId === target.desktopId;
	navigateToPanel(target.desktopId, target.panelId);
	if (!alreadyActive && dockview) {
		restorePanePreservingLayout(dockview, target.panelId);
	}
	return true;
}

/** Readies one exact source pane to take its presentation back from a closing
 * large window. It never moves this window: the Work view or the Space the
 * person is on stays in front. A cold Space mounts in the background so the
 * pane's terminal can register; the pane takes keyboard focus back only while
 * its Space is the one shown. */
export function prepareLargeViewSourcePane(
	target: LargeViewSourcePaneTarget,
): boolean {
	const dockview = sourcePaneDockview(target);
	if (dockview === null) return false;
	if (!dockview) requestDesktopPrewarm(target.desktopId);
	else if (shownSpaceId() === target.desktopId) {
		focusPanelContent(dockview, target.panelId);
	}
	return true;
}
