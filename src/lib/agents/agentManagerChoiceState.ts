import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { holdAgentManagerChoices } from "@/lib/agents/agentManagerLinkSync";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { sameAgentManagerChoice } from "@/lib/agents/relations/agentManagerLink";
import {
	agentManagerUnsupported,
	chooseAgentManager,
} from "@/lib/ipc/dureAgentManager";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Agents a backend left where they were: it predates manager links, or it
 * refused the move with `code`. */
export type AgentManagerMoveFailure = {
	readonly agentIds: readonly string[];
} & (
	| { readonly reason: "backend_outdated" }
	| { readonly reason: "refused"; readonly code: string }
);

function withChoice(
	agent: Agent,
	managerChoice: AgentManagerChoiceV1 | undefined,
): Agent {
	if (managerChoice) return { ...agent, managerChoice };
	const { managerChoice: _dropped, ...rest } = agent;
	return rest;
}

/** Records where a person put these agents: under another Agent, at the top
 * level, or back under the parent each one's Run recorded. The backend that
 * runs an agent owns its choice (#1288); an agent no backend runs keeps it on
 * its Agent record, as nothing else holds one for it. The Agent list shows
 * the move at once, in one change, and the link sync holds it while each
 * backend checks and records its agents. Agents a backend refused go back
 * where they were, unless something moved them since. Resolves to the agents
 * left where they were. An agent is never put under itself. */
export async function chooseAgentManagers(
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	choose: typeof chooseAgentManager = chooseAgentManager,
): Promise<AgentManagerMoveFailure[]> {
	const moved = new Set(agentIds);
	if ("agentId" in managerChoice) moved.delete(managerChoice.agentId);
	const byBackend = new Map<string, string[]>();
	const earlier = new Map<string, AgentManagerChoiceV1 | undefined>();
	for (const agent of useStore.getState().agents) {
		if (!moved.has(agent.id)) continue;
		earlier.set(agent.id, agent.managerChoice);
		const profileId = agentManagerBackendProfileId(agent);
		if (!profileId) continue;
		const ids = byBackend.get(profileId);
		if (ids) ids.push(agent.id);
		else byBackend.set(profileId, [agent.id]);
	}
	if (earlier.size === 0) return [];
	const releases = new Map(
		[...byBackend].map(([profileId, ids]) => [
			profileId,
			holdAgentManagerChoices(profileId, ids, managerChoice),
		]),
	);
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			earlier.has(agent.id) ? withChoice(agent, managerChoice) : agent,
		),
	}));
	const failures: AgentManagerMoveFailure[] = [];
	await Promise.all(
		[...byBackend].map(async ([profileId, ids]) => {
			const release = releases.get(profileId);
			try {
				await choose(profileId, ids, managerChoice);
			} catch (error) {
				const refused = new Set(ids);
				useStore.setState((state) => ({
					agents: state.agents.map((agent) =>
						refused.has(agent.id) &&
						sameAgentManagerChoice(agent.managerChoice, managerChoice)
							? withChoice(agent, earlier.get(agent.id))
							: agent,
					),
				}));
				release?.(earlier);
				failures.push(
					agentManagerUnsupported(error)
						? { reason: "backend_outdated", agentIds: ids }
						: {
								reason: "refused",
								agentIds: ids,
								code:
									error instanceof DureBackendRequestError
										? error.code
										: "agent_manager_choice_failed",
							},
				);
				return;
			}
			release?.();
		}),
	);
	return failures;
}
