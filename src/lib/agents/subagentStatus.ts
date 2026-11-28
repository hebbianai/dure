import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { ProviderConversationSubagent } from "@/lib/agents/providerConversationDiscovery";

/** How a provider's subagent shows in a conversation's history: the status
 * mark it draws (the shared agent status table) and the word beside it. A
 * running subagent breathes green like any working agent, a finished one
 * rests, a failed one is red. */
export const SUBAGENT_STATUS: Readonly<
	Record<
		ProviderConversationSubagent["status"],
		{ readonly state: AgentDisplayState; readonly labelKey: string }
	>
> = {
	running: { state: "working", labelKey: "sessions.status.running" },
	completed: { state: "waiting", labelKey: "common.done" },
	failed: { state: "error", labelKey: "common.failed" },
	unknown: { state: "unknown", labelKey: "common.unknown" },
};
