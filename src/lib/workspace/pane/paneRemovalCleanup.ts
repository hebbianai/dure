import type { DockviewApi } from "dockview-react";
import { markOnboardingDismissed } from "@/lib/onboarding/onboardingEntry";
import { movingPanels } from "@/lib/workspace/dock/dockRegistry";
import { panePinKey, unpinPane } from "@/lib/workspace/pane/panePin";
import { useStore } from "@/store";

// Panes dispose in a cascade while the app quits or reloads; none is closed.
let appUnloading = false;
window.addEventListener("beforeunload", () => {
	appUnloading = true;
});

export interface PaneRemovalSpace {
	readonly desktopId: string;
	/** The Space is replaying a stored layout or being torn down. */
	readonly replacingPanes: () => boolean;
}

/**
 * Removing a pane from Dockview is a view event. It also happens when a pane
 * moves to another Space, when a stored layout is projected and when the
 * Space or the app goes away. Hmux Sessions belong to their Host and outlive
 * views, so nothing here ends one (legacy runtime retired 2026-08-16). For as
 * long as the Dockview lives, a pane that really closed loses its pin, and
 * closing the guide records the person's decision not to open it again;
 * recreating the guide in another Space is not that decision.
 */
export function installPaneRemovalCleanup(
	api: DockviewApi,
	space: PaneRemovalSpace,
): void {
	api.onDidRemovePanel((panel) => {
		const moving = movingPanels.has(panel.id);
		if (!moving && !space.replacingPanes() && !appUnloading) {
			const key = panePinKey(space.desktopId, panel.id);
			useStore.setState((state) => {
				const next = unpinPane(state.pinnedPanes, key);
				return next === state.pinnedPanes
					? {}
					: { pinnedPanes: next as Record<string, boolean> };
			});
		}
		if (panel.api.component === "onboarding" && !moving) {
			markOnboardingDismissed();
		}
	});
}
