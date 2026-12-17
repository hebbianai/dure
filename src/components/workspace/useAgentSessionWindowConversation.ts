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
	currentAgentSessionSource,
	followedSessionWindowAgent,
	followSessionWindow,
	subscribeAgentSessionSource,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { resolveMountedWorkspaceWindow } from "@/lib/workspace/window/mountedWorkspaceWindow";
import { spaceWindowLabel } from "@/lib/workspace/window/windowLabel";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const panesOf = (agentId: string) =>
	agentPaneLocations(useStore.getState().layouts)
		.filter((pane) => pane.agentId === agentId)
		.map(({ desktopId, panelId }) => ({
			desktopId,
			ownerId: `${desktopId}:${panelId}`,
		}));

/** The pane another Agent's large window opens from, and the window that shows
 * it. This window has no panes: the Agent's own window would answer to a pane
 * that is not there. `near` is where this one was opened from. */
async function sourceOf(
	agentId: string,
	near: AgentSessionSource,
): Promise<AgentSessionSource> {
	// A large window that is open already keeps the source it was opened from.
	if (agentSessionWindowIsOpen(agentId)) {
		return currentAgentSessionSource(agentId, near);
	}
	const [pane] = panesOf(agentId);
	const space = useStore
		.getState()
		.spaces.find(({ id }) => id === pane?.desktopId);
	if (!pane || !space) return { windowLabel: near.windowLabel };
	return {
		windowLabel: await resolveMountedWorkspaceWindow(space.id).then(
			({ windowLabel }) => windowLabel,
			() => spaceWindowLabel(space),
		),
		paneOwnerId: pane.ownerId,
	};
}

/** Whether an Agent is open besides this window and the pane it was opened
 * from, which follows the conversation by itself. An Agent is shown once. */
export function isAgentOpenElsewhere(
	agentId: string,
	source: AgentSessionSource,
): boolean {
	return (
		agentSessionWindowIsOpen(agentId) ||
		panesOf(agentId).some(({ ownerId }) => ownerId !== source.paneOwnerId)
	);
}

/** The Agent this window shows: the one it was opened for, or the one that
 * conversation went on in. The window keeps its label, so it records whom it
 * shows; asking for the first Agent again brings that one back. */
export function useShownAgentId(
	openedFor: string,
	onSource: (source: AgentSessionSource) => void,
): readonly [string, (agentId: string) => void] {
	// A window whose page was loaded again still shows whom it had followed to.
	const [shown, show] = useState(
		() => followedSessionWindowAgent(getCurrentWindow().label) ?? openedFor,
	);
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

async function openOwnWindow(agentId: string, near: AgentSessionSource) {
	const { windowLabel, paneOwnerId } = await sourceOf(agentId, near);
	const state = useStore.getState();
	const agent = state.agents.find(({ id }) => id === agentId);
	const title = agent && agentTitle(agent, state);
	await openAgentSessionWindow(agentId, title, paneOwnerId, windowLabel);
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
		showAgent: (agentId) => void openOwnWindow(agentId, source),
		...(source.paneOwnerId ? { signIn: close } : {}),
		close,
	});
	return { ended, ...recovery };
}
