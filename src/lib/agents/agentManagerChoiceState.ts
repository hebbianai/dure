import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { useStore } from "@/store";

/** Records where a person put one agent: under another Agent, or at the top
 * level. The relation owner reads it as the agent's highest-priority fact; the
 * Run parent stays recorded beside it. An agent is never put under itself. */
export function setAgentManagerChoice(
	agentId: string,
	managerChoice: AgentManagerChoiceV1,
): void {
	if ("agentId" in managerChoice && managerChoice.agentId === agentId) return;
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			agent.id === agentId ? { ...agent, managerChoice } : agent,
		),
	}));
}
