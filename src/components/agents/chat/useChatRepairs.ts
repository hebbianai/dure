import { useEffect } from "react";

import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationTypes";

/** How a Chat's backend repairs its latest failed turn after a passing fault
 * (#4529): with the wait it listed for that failure, or about to, while it
 * reports no error of it. */
export function useChatRepairs(
	agentId: string,
	page: Pick<AgentTimelinePageV1, "latestFailure" | "recovery"> | null | undefined,
): Pick<ChatTurnFailureRecovery, "repairs"> {
	const listed = useAgentAttention((state) => state.recoveryFaults[agentId]);
	const rests = useAgentAttention((state) => state.displayStates[agentId] === "waiting");
	const failure = page?.latestFailure?.reason === "provider_error" ? page.latestFailure : undefined;
	const attempt = page?.recovery?.failureItemId === failure?.itemId ? page?.recovery : undefined;
	const fault = attempt && listed?.attemptId === attempt.attemptId ? listed : undefined;
	// The list is read now and then: an attempt it doesn't name yet is new.
	const unlisted = attempt && !attempt.stopped && !fault ? attempt.attemptId : undefined;
	useEffect(() => {
		if (unlisted) refreshAgentRecovery();
	}, [unlisted]);
	if (!failure || !(fault || rests)) return {};
	return { repairs: fault ? { atMs: attempt?.resumeAtMs, fault } : {} };
}
