import type { IDockviewPanelProps } from "dockview-react";
import { useCallback, useEffect, useState } from "react";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { carryUnsentToContinuation } from "@/lib/sessions/recovery/continuedConversationDrafts";
import { noteContinuedConversation } from "@/lib/sessions/recovery/continuedConversationNotes";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { isAgentPaneMounted } from "@/lib/workspace/layout/agentPaneLocations";
import { followConversationInPane } from "@/lib/workspace/pane/followConversationInPane";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The Agent that certainly goes on with this one's conversation. */
function useCertainSuccessor(agent: Agent | undefined): string | undefined {
	const continuation = useConversationContinuation(agent);
	return continuation.state === "certain" ? continuation.agentId : undefined;
}

const findAgent = (agentId: string) =>
	useStore.getState().agents.find(({ id }) => id === agentId);

/** A pane whose Agent's conversation certainly went on elsewhere shows that
 * Agent, where it stands and without taking the focus, and what was typed here
 * and not sent goes along. It starts nothing: the session is already running. */
export function useFollowConversationInPane(
	agent: Agent | undefined,
	{ api, containerApi }: Pick<IDockviewPanelProps, "api" | "containerApi">,
): void {
	const successor = useCertainSuccessor(agent);
	useEffect(() => {
		const next = successor ? findAgent(successor) : undefined;
		if (!agent || !next) return;
		const followed = followConversationInPane({
			api: containerApi,
			panelApi: api,
			endedAgentId: agent.id,
			agentId: next.id,
		});
		// Unsent text lives in this window's memory. It goes where a composer of
		// this window shows it, or stays where a resume finds it again.
		if (followed || isAgentPaneMounted(next.id, mountedDockviewEntries())) {
			carryUnsentToContinuation(agent.id, next);
		}
		if (followed) noteContinuedConversation(agent, next);
	}, [agent, successor, api, containerApi]);
}

/** The same Agent, but only while that is news to a surface a person opened
 * on this one: someone who opens an ended record, or left one open, after the
 * app moved on from it wants to read that one. What happens after the Agent
 * ran again there is news. Mount it per Agent. */
function useNewSuccessor(agent: Agent): string | undefined {
	const successor = useCertainSuccessor(agent);
	const [known, setKnown] = useState(
		() => agent.id in useContinuedConversations.getState().continued,
	);
	const running = useStore(
		(state) =>
			state.agentActivity[agent.id] !== "exited" &&
			state.sessionAgentRuntimeState[agent.sessionId]?.lifecycle === "running",
	);
	useEffect(() => {
		if (running) setKnown(false);
	}, [running]);
	return known ? undefined : successor;
}

/** A Work column, or a large window, follows what is news. `show` switches it
 * and returns whether it did. Unsent text goes along, as in a pane. */
export function useFollowNewConversation(
	agent: Agent,
	show: (agentId: string) => boolean,
): void {
	const successor = useNewSuccessor(agent);
	useEffect(() => {
		const next = successor ? findAgent(successor) : undefined;
		if (!next || !show(next.id)) return;
		carryUnsentToContinuation(agent.id, next);
		noteContinuedConversation(agent, next);
	}, [agent, successor, show]);
}

export function useFollowConversationInWork(agent: Agent): void {
	const followColumn = useWorkViewStore((state) => state.followColumn);
	const show = useCallback(
		(next: string) => {
			followColumn(agent.id, next);
			return true;
		},
		[agent.id, followColumn],
	);
	useFollowNewConversation(agent, show);
}
