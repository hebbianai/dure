import type { IDockviewPanelProps } from "dockview-react";
import { useEffect, useRef } from "react";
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

/** A Work column follows as a pane does, but only what is news: a person who
 * opens an ended record, or left one open, after the app moved on from it
 * wants to read that one. What happens after the Agent ran again in the column
 * is news. Mount it per Agent. */
export function useFollowConversationInWork(agent: Agent): void {
	const successor = useCertainSuccessor(agent);
	const followColumn = useWorkViewStore((state) => state.followColumn);
	const known = useRef<string | undefined>(
		useContinuedConversations.getState().continued[agent.id]?.nextAgentId,
	);
	const running = useStore(
		(state) =>
			state.agentActivity[agent.id] !== "exited" &&
			state.sessionAgentRuntimeState[agent.sessionId]?.lifecycle === "running",
	);
	useEffect(() => {
		if (running) known.current = undefined;
	}, [running]);
	useEffect(() => {
		const next = successor ? findAgent(successor) : undefined;
		if (!next || known.current !== undefined) return;
		followColumn(agent.id, next.id);
		carryUnsentToContinuation(agent.id, next);
		noteContinuedConversation(agent, next);
	}, [agent, successor, followColumn]);
}
