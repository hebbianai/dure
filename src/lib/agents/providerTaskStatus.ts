import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { ProviderConversationSubagent } from "@/lib/agents/providerConversationDiscovery";

/** Where a provider's own task stands: a subagent in a conversation's
 * history, or a piece of an agent's background work. */
export type ProviderTaskStatus =
	| ProviderConversationSubagent["status"]
	| "stopped";

/** How a provider's task shows: the status mark it draws (the shared agent
 * status table) and the word beside it. A running task breathes green like
 * any working agent, a finished one rests, a failed one is red, and one
 * stopped before it finished is hollow like an exited agent. */
export const PROVIDER_TASK_STATUS: Readonly<
	Record<
		ProviderTaskStatus,
		{ readonly state: AgentDisplayState; readonly labelKey: string }
	>
> = {
	running: { state: "working", labelKey: "sessions.status.running" },
	completed: { state: "waiting", labelKey: "common.done" },
	failed: { state: "error", labelKey: "common.failed" },
	stopped: { state: "exited", labelKey: "common.stopped" },
	unknown: { state: "unknown", labelKey: "common.unknown" },
};
