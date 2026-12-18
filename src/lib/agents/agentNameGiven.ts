import { normalizeAgentDisplayName } from "@/lib/agents/agentDisplayName";
import type { ContinuedConversationsByEndedAgent } from "@/lib/sessions/recovery/continuedConversations";
import { leftByContinuation } from "@/lib/sessions/recovery/conversationContinuation";
import type { Agent } from "@/types";

/**
 * Whether a person gave the title this desktop shows for the Agent, so a
 * phone keeps it where a full Host's own hub names the same agent (#2247): the
 * Host knows only the name the agent was started with.
 *
 * A stored name counts as given. Only what Dure wrote itself does not: a title
 * quick dispatch suggested, and the "name (1)" an ended record is left with.
 * One stored before Dure recorded which is which counts as given, so both
 * screens show the agent under one name.
 */
export function agentNameGiven(
	agent: Agent,
	agents: readonly Agent[],
	continued: ContinuedConversationsByEndedAgent,
): boolean {
	const name = normalizeAgentDisplayName(agent.name, agent.displayName);
	return (
		name !== undefined &&
		name !== agent.suggestedName &&
		!leftByContinuation(agents, agent, continued)
	);
}
