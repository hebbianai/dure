import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { useStore } from "@/store";

/** Records where a person put these agents, in one change: under another
 * Agent, or at the top level. The relation owner reads it as each agent's
 * highest-priority fact; the Run parent stays recorded beside it. An agent is
 * never put under itself. */
export function setAgentManagerChoice(
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
): void {
	const moved = new Set(agentIds);
	if ("agentId" in managerChoice) moved.delete(managerChoice.agentId);
	if (moved.size === 0) return;
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			moved.has(agent.id) ? { ...agent, managerChoice } : agent,
		),
	}));
}
