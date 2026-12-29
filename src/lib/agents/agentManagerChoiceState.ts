import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { holdAgentManagerChoices } from "@/lib/agents/agentManagerLinkSync";
import { type AgentManagerMoveFailure, reportTopLevelMoves } from "@/lib/agents/agentManagerMoveReport";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import {
	sameAgentManagerChoice,
	withManagerChoice,
} from "@/lib/agents/relations/agentManagerLink";
import {
	type RetainedNoticeParent,
	agentManagerUnsupported,
	chooseAgentManager,
} from "@/lib/ipc/dureAgentManager";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

/** Records where a person put these agents: under another Agent, at the top
 * level, or back under the parent each one's Run recorded. The backend that
 * runs an agent owns its choice (#1288), and this computer's the one that
 * puts a server's agent under an agent here (#2823); an agent no backend runs
 * keeps it on its Agent record, as nothing else holds one for it. The Agent
 * list shows the move at once, in one change, and the link sync holds it
 * while each backend checks and records its agents. Agents a backend refused
 * go back where they were, unless something moved them since. Resolves to the
 * agents left where they were. An agent is never put under itself. */
export async function chooseAgentManagers(
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	choose: typeof chooseAgentManager = chooseAgentManager,
): Promise<AgentManagerMoveFailure[]> {
	const moved = new Set(agentIds);
	if ("agentId" in managerChoice) moved.delete(managerChoice.agentId);
	const byBackend = new Map<string, string[]>();
	const earlier = new Map<string, AgentManagerChoiceV1 | undefined>();
	const { agents } = useStore.getState();
	const manager =
		"agentId" in managerChoice &&
		agents.find((agent) => agent.id === managerChoice.agentId);
	/** Whether these Agents, which `profileId` runs, go under one of this
	 * computer's. */
	const managerHere = (profileId: string) =>
		profileId !== "local" &&
		Boolean(manager && agentManagerBackendProfileId(manager) === "local");
	for (const agent of agents) {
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
			holdAgentManagerChoices(ids, managerChoice),
		]),
	);
	useStore.setState((state) => ({
		agents: state.agents.map((agent) =>
			earlier.has(agent.id) ? withManagerChoice(agent, managerChoice) : agent,
		),
	}));
	const failures: AgentManagerMoveFailure[] = [];
	const retained = new Map<string, RetainedNoticeParent>();
	await Promise.all(
		[...byBackend].map(async ([profileId, ids]) => {
			try {
				// Released first: the sync would record a refused move again.
				const recipients = await choose(
					profileId,
					ids,
					managerChoice,
					managerHere(profileId),
				).finally(releases.get(profileId));
				if (recipients) {
					for (const [id, parent] of recipients) retained.set(id, parent);
				}
			} catch (error) {
				const refused = new Set(ids);
				useStore.setState((state) => ({
					agents: state.agents.map((agent) =>
						refused.has(agent.id) &&
						sameAgentManagerChoice(agent.managerChoice, managerChoice)
							? withManagerChoice(agent, earlier.get(agent.id))
							: agent,
					),
				}));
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
			}
		}),
	);
	if ("topLevel" in managerChoice) {
		for (const failure of failures) {
			for (const id of failure.agentIds) moved.delete(id);
		}
		reportTopLevelMoves(moved, retained);
	}
	return failures;
}
