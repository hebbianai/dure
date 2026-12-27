import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";

/** How a Chat's backend repairs its latest failed turn after a passing fault
 * (#4529): with the wait it listed, or about to, while it reports no error of
 * that failure. */
export function useChatRepairs(
	agentId: string,
	failed: TurnFailureReason | undefined,
): Pick<ChatTurnFailureRecovery, "repairs"> {
	const atMs = useAgentAttention((state) => state.recoveryWaits[agentId]);
	const fault = useAgentAttention((state) => state.recoveryFaults[agentId]);
	const rests = useAgentAttention((state) => state.displayStates[agentId] === "waiting");
	if (failed !== "provider_error" || !(fault || rests)) return {};
	return { repairs: fault ? { atMs, fault } : {} };
}
