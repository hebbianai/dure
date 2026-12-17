import { useEffect } from "react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useWindowMainView } from "@/lib/sidebar/windowSidebarStore";
import { isAgentPaneSeen } from "@/lib/workspace/layout/agentPaneLocations";

export interface AgentPaneAttentionApi {
	readonly isActive: boolean;
	readonly isVisible: boolean;
	onDidActiveChange(listener: () => void): { dispose(): void };
	onDidVisibilityChange(listener: () => void): { dispose(): void };
}

/** A visible, focused pane acknowledges each attention episode exactly where
 * notification suppression makes the same user-presence decision, and reads
 * the agent's turns through the newest one it shows. While the Work view
 * covers the Spaces deck nothing is seen; returning to Spaces checks again. */
export function useAgentPaneAttentionAck(
	agentId: string,
	api: AgentPaneAttentionApi,
): void {
	const attentionEpisode = useAgentAttention(
		(state) => state.episodes[agentId] ?? 0,
	);
	// A turn count the watcher read without an episode (its first reading, a
	// new Host) is shown too.
	const turnShown = useAgentAttention((state) => {
		const counted = state.turns[agentId];
		return counted && `${counted.terminalEpoch}\u0000${counted.completed}`;
	});
	const mainView = useWindowMainView();
	useEffect(() => {
		if (mainView !== "spaces") return;
		const acknowledgeIfVisible = () => {
			if (isAgentPaneSeen(api, document.hasFocus())) {
				useAgentAttention.getState().ack(agentId);
			}
		};
		acknowledgeIfVisible();
		const activeDisposable = api.onDidActiveChange(acknowledgeIfVisible);
		const visibleDisposable = api.onDidVisibilityChange(acknowledgeIfVisible);
		window.addEventListener("focus", acknowledgeIfVisible);
		return () => {
			activeDisposable.dispose();
			visibleDisposable.dispose();
			window.removeEventListener("focus", acknowledgeIfVisible);
		};
	}, [agentId, api, attentionEpisode, turnShown, mainView]);
}
