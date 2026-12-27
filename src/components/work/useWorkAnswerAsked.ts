import { useLayoutEffect } from "react";
import { answersOnlyInTerminal } from "@/lib/work/agentInWork";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Shows the agent's own terminal once, when the person came to answer the
 * agent and only that takes the answer (#4173). Without an agent, or with one
 * whose session ended, what was asked just ends. */
export function useWorkAnswerAsked(
	key: string,
	agent: Agent | undefined,
	showTerminal: () => void,
) {
	const asked = useWorkConversationStore((state) => state.answerAsked === key);
	const inTerminal = useStore((state) =>
		agent
			? answersOnlyInTerminal(agent, state.sessionAgentRuntimeState[agent.sessionId])
			: false,
	);
	useLayoutEffect(() => {
		if (!asked || inTerminal === undefined) return;
		useWorkConversationStore.getState().answerTaken(key);
		if (inTerminal) showTerminal();
	}, [asked, inTerminal, key, showTerminal]);
}
