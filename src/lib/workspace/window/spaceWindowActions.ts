import type { UnlistenFn } from "@tauri-apps/api/event";
import { restoreHiddenFilePaneOnDesktop } from "@/lib/files/fileViewerPane";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { openAgentPanelOnDesktop } from "@/lib/workspace/dock";
import { openBrowserPanelOnDesktop } from "@/lib/workspace/dock/openBrowserPanel";
import { openMobileSimulatorPanelOnDesktop } from "@/lib/workspace/dock/openMobileSimulatorPanel";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { openTerminalOnDesktop } from "@/lib/workspace/dock/terminalOpen";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { popoutWindowLabel } from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";
import {
	parseSpaceWindowActionRequest,
	SPACE_WINDOW_ACTION_EVENT,
	type SpaceWindowAction,
	thisWindowShows,
} from "./spaceWindow";

/** Does in this window what another one asked for a Space that only this
 *  window shows, through what a click in this window goes through. An agent
 *  or a hidden file pane that this window does not know is left alone. */
export function performSpaceWindowAction(
	spaceId: string,
	action: SpaceWindowAction,
): void {
	switch (action.kind) {
		case "focus-pane":
			navigateToPanel(spaceId, action.panelId);
			return;
		case "open-agent": {
			const agent = useStore
				.getState()
				.agents.find(({ id }) => id === action.agentId);
			if (agent) openAgentPanelOnDesktop(spaceId, agent);
			return;
		}
		case "open-terminal":
			openTerminalOnDesktop(spaceId, action.terminal);
			return;
		case "open-browser":
			openBrowserPanelOnDesktop(spaceId, action.url);
			return;
		case "open-mobile-simulator":
			openMobileSimulatorPanelOnDesktop(spaceId);
			return;
		case "restore-file-pane": {
			const record = useHiddenFilePanes.getState().hidden[action.panelId];
			if (record) restoreHiddenFilePaneOnDesktop(spaceId, action.panelId, record);
			return;
		}
	}
}

/** Listens, in the window of the popout Space `spaceId`, for what other
 *  windows ask it to do there (`startSpaceWindowRequests` sends it). That
 *  window starts this with its page, long before it shows the Space, which is
 *  what a sender waits for. Whatever goes wrong is a rejection, never a throw
 *  that would stop the page starting it. */
export async function startSpaceWindowActions(
	spaceId: string,
): Promise<UnlistenFn> {
	return listenWhenReady<unknown>(
		SPACE_WINDOW_ACTION_EVENT,
		(event) => {
			const request = parseSpaceWindowActionRequest(event.payload);
			if (!request) return;
			const space = useStore
				.getState()
				.spaces.find(({ id }) => id === request.spaceId);
			// Any other window would only ask on for that Space's window.
			if (space?.kind !== "popout" || !thisWindowShows(space)) return;
			performSpaceWindowAction(request.spaceId, request.action);
		},
		{ target: { kind: "WebviewWindow", label: popoutWindowLabel(spaceId) } },
	);
}
