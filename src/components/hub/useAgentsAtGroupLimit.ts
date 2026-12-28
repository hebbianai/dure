import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { reportsQuotaGroups } from "@/lib/usage/quotaGroup";
import {
	type AgentSessionWindowTarget,
	agentSessionWindowTarget,
} from "@/lib/workspace/window/agentSessionWindowTarget";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The agents their backends list at a limit, where limits are per group of
 * models, each with where its session is read. One that goes on by itself
 * after the reset counts too. */
export function useAgentsAtGroupLimit(): readonly { readonly agent: Agent; readonly target: AgentSessionWindowTarget }[] {
	const agents = useStore((state) => state.agents);
	const terminals = useAgentAttention((state) => state.recoveryLimits);
	const waited = useAgentAttention((state) => state.waitedLimits);
	const chats = useAgentAttention((state) => state.chatLimits);
	return agents.flatMap((agent) => {
		if (!reportsQuotaGroups(agent.provider)) return [];
		const target = agentSessionWindowTarget(agent);
		const limited = target?.kind === "chat" ? chats[agent.id] : (terminals[agent.id] ?? waited[agent.id]);
		return target && limited !== undefined ? [{ agent, target }] : [];
	});
}
