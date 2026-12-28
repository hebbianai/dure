import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import { leaveStartRefusalOnPane } from "@/lib/sessions/launch/managedAgentFirstStart";
import { showErrorToast } from "@/lib/toast";
import { openAgentPanel, withDesktopDockview } from "@/lib/workspace/dock";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import type { Agent } from "@/types";

/** The agent is registered. Its pane asks how to sign in on the server. */
export function presentServerSignIn(
	agent: Agent,
	cause: unknown,
	desktopId: string,
	windowLabel?: string,
	position?: PanelPosition,
	paneId?: string,
): boolean {
	const signIn = serverSignInNeeded(cause);
	if (!signIn) return false;
	withDesktopDockview(
		desktopId,
		() => {
			const panelId = openAgentPanel(desktopId, agent, position);
			if (panelId) leaveStartRefusalOnPane({ desktopId, panelId }, cause);
		},
		{ kind: "open-agent", agentId: agent.id },
	);
	// Another window's pane doesn't know this start was refused.
	if (windowLabel && windowLabel !== getCurrentWebviewWindow().label)
		showErrorToast(signIn, paneId ? { paneId } : undefined);
	return true;
}
