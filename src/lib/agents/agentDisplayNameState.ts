import { normalizeAgentDisplayName } from "@/lib/agents/agentDisplayName";
import { useStore } from "@/store";

/** Changes only the name shown, never the slug, worktree, branch or session it
 * was started with. `agentNameSync` tells the Agent's backend. */
export function renameAgentDisplayName(agentId: string, value: string): void {
	useStore.setState((state) => ({
		agents: state.agents.map((agent) => {
			if (agent.id !== agentId) return agent;
			// The person's words now, also where Dure had made up the same ones.
			const { suggestedName: _madeUp, ...rest } = agent;
			return {
				...rest,
				displayName: normalizeAgentDisplayName(agent.name, value),
			};
		}),
	}));
}

/** Quick dispatch names the agent by its prompt, once it runs. A name a person
 * gave it meanwhile stands. */
export function suggestAgentDisplayName(agentId: string, value: string): void {
	useStore.setState((state) => ({
		agents: state.agents.map((agent) => {
			const suggestedName = normalizeAgentDisplayName(agent.name, value);
			return agent.id === agentId && suggestedName && !agent.displayName?.trim()
				? { ...agent, displayName: suggestedName, suggestedName }
				: agent;
		}),
	}));
}
