import type { IDockviewPanelProps } from "dockview-react";
import { useEffect, useState } from "react";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { carryUnsentToContinuation } from "@/lib/sessions/recovery/continuedConversationDrafts";
import { noteContinuedConversation } from "@/lib/sessions/recovery/continuedConversationNotes";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { followConversationInPane } from "@/lib/workspace/pane/followConversationInPane";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The Agent that certainly goes on with this one's conversation. What was
 * typed here and not sent is in that Agent's composer from then on, whether
 * this surface switches to it or not. */
function useCertainSuccessor(agent: Agent | undefined): string | undefined {
	const continuation = useConversationContinuation(agent);
	const successor =
		continuation.state === "certain" ? continuation.agentId : undefined;
	useEffect(() => {
		const next = findAgent(successor);
		if (agent && next) carryUnsentToContinuation(agent.id, next);
	}, [agent, successor]);
	return successor;
}

const findAgent = (agentId: string | undefined) =>
	useStore.getState().agents.find(({ id }) => id === agentId);

function noteFollowed(ended: Agent, successor: string): void {
	const next = findAgent(successor);
	if (next) noteContinuedConversation(ended, next);
}

/** A pane whose Agent's conversation certainly went on elsewhere shows that
 * Agent, where it stands and without taking the focus. It starts nothing:
 * the session is already running. */
export function useFollowConversationInPane(
	agent: Agent | undefined,
	{ api, containerApi }: Pick<IDockviewPanelProps, "api" | "containerApi">,
): void {
	const successor = useCertainSuccessor(agent);
	useEffect(() => {
		if (
			agent &&
			successor &&
			followConversationInPane({
				api: containerApi,
				panelApi: api,
				agentId: successor,
			})
		) {
			noteFollowed(agent, successor);
		}
	}, [agent, successor, api, containerApi]);
}

/** A Work column follows as a pane does. It only follows what happens while
 * it is open: a person who opens the ended record wants to read that one.
 * Mount it per Agent. */
export function useFollowConversationInWork(agent: Agent): void {
	const successor = useCertainSuccessor(agent);
	const followColumn = useWorkViewStore((state) => state.followColumn);
	const [openedOn] = useState(successor);
	useEffect(() => {
		if (!successor || successor === openedOn) return;
		followColumn(agent.id, successor);
		noteFollowed(agent, successor);
	}, [agent, successor, openedOn, followColumn]);
}
