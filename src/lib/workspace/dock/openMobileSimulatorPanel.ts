import type { DockviewApi } from "dockview-react";
import { t } from "@/lib/i18n";
import { withDesktopDockview } from "@/lib/workspace/dock";
import { dockPanelReference } from "@/lib/workspace/dock/dockPanelParameters";
import { waitForDesktopDockview } from "@/lib/workspace/dock/dockRegistry";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import { openOrFocusPanel } from "@/lib/workspace/dock/openOrFocusPanel";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { createPaneId } from "@/lib/workspace/pane/paneIdentity";
import { useStore } from "@/store";

function openMobileSimulatorPanel(api: DockviewApi) {
	const existing = api.panels.find(
		(panel) => dockPanelReference(panel).component === "mobileSimulator",
	);
	const panelId = existing?.id ?? createPaneId();
	openOrFocusPanel({
		api,
		panelId,
		component: "mobileSimulator",
		title: t("panels.mobile.title"),
		params: {},
	});
	return { panelId, component: "mobileSimulator", reused: Boolean(existing) };
}

export function openMobileSimulatorPanelOnDesktop(desktopId: string): void {
	withDesktopDockview(desktopId, openMobileSimulatorPanel, {
		kind: "open-mobile-simulator",
	});
}

/** Opens the simulator in a Space for a request, such as a CLI call's, and
 * answers where it is. The Space's layout is saved with the pane here: a
 * request can come while another window has the keyboard, and only the window
 * that has it saves a layout by itself (Workspace.tsx). */
export async function openMobileSimulatorPanelInSpace(spaceId: string) {
	const state = useStore.getState();
	if (!state.spaces.some((space) => space.id === spaceId))
		throw new Error(`Space ${spaceId} does not exist`);
	state.setActiveSpace(spaceId, "reveal");
	const api = await waitForDesktopDockview(spaceId);
	if (!api) throw new Error(`Space ${spaceId} is not mounted`);
	return commitExplicitDockviewMutation({
		desktopId: spaceId,
		api,
		mutate: () => openMobileSimulatorPanel(api),
		targetChangedError: () =>
			new PaneCommandError(
				"pane_changed",
				`Space ${spaceId} changed before the simulator pane was saved`,
			),
	});
}
