import { agentManagerBackendProfileId } from "@/lib/agents/agentManagerLinkSync";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { sameAgentManagerChoice } from "@/lib/agents/relations/agentManagerLink";
import {
	agentManagerUnsupported,
	chooseAgentManager,
} from "@/lib/ipc/dureAgentManager";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Agents a move left where they were, and why. */
export type AgentManagerMoveFailure = {
	readonly agentIds: readonly string[];
} & (
	| { readonly reason: "no_backend" | "backend_outdated" }
	| { readonly reason: "failed"; readonly message: string }
);

function withChoice(
	agent: Agent,
	managerChoice: AgentManagerChoiceV1 | undefined,
): Agent {
	if (managerChoice) return { ...agent, managerChoice };
	const { managerChoice: _dropped, ...rest } = agent;
	return rest;
}

/** Records where a person put these agents: under another Agent, or at the
 * top level. The backend that runs them owns the choice (#1288). The Agent
 * list shows it at once, as the person asked, in one change; each backend
 * then checks and records its agents, and the agents a backend refused go
 * back where they were, unless something moved them since. The relation
 * owner reads the choice as each agent's highest-priority fact. Resolves to
 * the agents left where they were. An agent is never put under itself. */
export async function chooseAgentManagers(
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	choose: typeof chooseAgentManager = chooseAgentManager,
): Promise<AgentManagerMoveFailure[]> {
	const moved = new Set(agentIds);
	if ("agentId" in managerChoice) moved.delete(managerChoice.agentId);
	const byBackend = new Map<string, string[]>();
	const unbacked: string[] = [];
	const earlier = new Map<string, AgentManagerChoiceV1 | undefined>();
	for (const agent of useStore.getState().agents) {
		if (!moved.has(agent.id)) continue;
		const profileId = agentManagerBackendProfileId(agent);
		if (!profileId) {
			unbacked.push(agent.id);
			continue;
		}
		earlier.set(agent.id, agent.managerChoice);
		const ids = byBackend.get(profileId);
		if (ids) ids.push(agent.id);
		else byBackend.set(profileId, [agent.id]);
	}
	if (earlier.size > 0) {
		useStore.setState((state) => ({
			agents: state.agents.map((agent) =>
				earlier.has(agent.id) ? withChoice(agent, managerChoice) : agent,
			),
		}));
	}
	const restore = (ids: readonly string[]) => {
		const refused = new Set(ids);
		useStore.setState((state) => ({
			agents: state.agents.map((agent) =>
				refused.has(agent.id) &&
				sameAgentManagerChoice(agent.managerChoice, managerChoice)
					? withChoice(agent, earlier.get(agent.id))
					: agent,
			),
		}));
	};
	const failures: AgentManagerMoveFailure[] =
		unbacked.length > 0 ? [{ reason: "no_backend", agentIds: unbacked }] : [];
	await Promise.all(
		[...byBackend].map(async ([profileId, ids]) => {
			try {
				await choose(profileId, ids, managerChoice);
			} catch (error) {
				restore(ids);
				failures.push(
					agentManagerUnsupported(error)
						? { reason: "backend_outdated", agentIds: ids }
						: {
								reason: "failed",
								agentIds: ids,
								message: error instanceof Error ? error.message : String(error),
							},
				);
			}
		}),
	);
	return failures;
}
