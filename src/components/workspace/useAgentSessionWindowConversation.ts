// The large window's side of a conversation that ended in the Agent it shows
// and went on in another one (#2385).
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useState } from "react";
import { useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";
import { agentTitle } from "@/lib/agents/agentTitle";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import {
	type AgentSessionSource,
	agentSessionWindowIsOpen,
	followSessionWindow,
	subscribeAgentSessionSource,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const paneOwnerIds = (agentId: string) =>
	agentPaneLocations(useStore.getState().layouts)
		.filter((pane) => pane.agentId === agentId)
		.map(({ desktopId, panelId }) => `${desktopId}:${panelId}`);

/** Whether an Agent is open besides this window and the pane it was opened
 * from, which follows the conversation by itself. An Agent is shown once. */
export function isAgentOpenElsewhere(
	agentId: string,
	source: AgentSessionSource,
): boolean {
	return (
		agentSessionWindowIsOpen(agentId) ||
		paneOwnerIds(agentId).some((owner) => owner !== source.paneOwnerId)
	);
}

/** The Agent this window shows: the one it was opened for, or the one that
 * conversation went on in. The window keeps its label, so it records whom it
 * shows; asking for the first Agent again brings that one back. */
export function useShownAgentId(
	openedFor: string,
	onSource: (source: AgentSessionSource) => void,
): readonly [string, (agentId: string) => void] {
	const [shown, show] = useState(openedFor);
	useEffect(() => {
		if (shown === openedFor) return;
		const forget = followSessionWindow(getCurrentWindow().label, shown);
		const stop = subscribeAgentSessionSource(openedFor, (source) => {
			onSource(source);
			show(openedFor);
		});
		return () => {
			stop();
			forget();
		};
	}, [shown, openedFor, onSource]);
	return [shown, show];
}

/** The end bar of a large window, as the Agent's pane and its Work column have
 * it. Signing in needs the pane: closing the window goes back to it. */
export function useAgentSessionWindowRecovery(
	agent: Agent,
	source: AgentSessionSource,
) {
	const ended = useStore((state) => state.agentActivity[agent.id] === "exited");
	const close = useCallback(() => {
		getCurrentWindow()
			.close()
			.catch(() => {});
	}, []);
	const recovery = useEndedSessionRecovery(agent, {
		showAgent: (agentId) => {
			const state = useStore.getState();
			const next = state.agents.find(({ id }) => id === agentId);
			void openAgentSessionWindow(
				agentId,
				next && agentTitle(next, state),
				paneOwnerIds(agentId)[0],
			);
		},
		...(source.paneOwnerId ? { signIn: close } : {}),
		close,
	});
	return { ended, ...recovery };
}
