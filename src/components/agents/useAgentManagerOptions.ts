// The Agents a person can put agents under, as a row menu lists them: likely
// managers first, each with its state and what tells it apart. The choosing is
// pure (agentManagerOptions.ts); this hook reads the stores.
import { useMemo } from "react";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useAgentRowTitles } from "@/components/agents/useAgentRowFacts";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentManagerLinkSync";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	type AgentManagerCandidateDetail,
	type AgentManagerCandidates,
	agentManagerCandidateDetails,
	agentManagerCandidates,
} from "@/lib/agents/relations/agentManagerOptions";
import { useStore } from "@/store";

export interface AgentManagerOption {
	readonly agentId: string;
	readonly title: string;
	readonly state?: AgentDisplayState;
	readonly detail?: AgentManagerCandidateDetail;
}

export function useAgentManagerOptions(
	agentIds: readonly string[],
): AgentManagerCandidates<AgentManagerOption> {
	const agents = useStore((state) => state.agents);
	const relations = useAgentRelations();
	const displayStates = useAgentAttention((state) => state.displayStates);
	const { moving, manager, topLevel, overridden, likely, rest } = useMemo(
		() =>
			agentManagerCandidates(
				agentIds,
				agents,
				relations,
				displayStates,
				agentManagerBackendProfileId,
			),
		[agentIds, agents, relations, displayStates],
	);
	const candidates = useMemo(() => [...likely, ...rest], [likely, rest]);
	const ids = useMemo(() => candidates.map((agent) => agent.id), [candidates]);
	const titles = useAgentRowTitles(ids);
	const activityAt = useAgentsActivityAt(candidates);
	return useMemo(() => {
		const titleOf = new Map(ids.map((id, index) => [id, titles[index] ?? id]));
		const details = agentManagerCandidateDetails(
			candidates.map((agent) => ({
				id: agent.id,
				title: titleOf.get(agent.id) ?? agent.id,
				name: agent.name,
				branch: agent.branch,
				worktreePath: agent.worktreePath,
				activityAt: activityAt.get(agent.id),
			})),
		);
		const option = ({ id }: { id: string }): AgentManagerOption => ({
			agentId: id,
			title: titleOf.get(id) ?? id,
			state: displayStates[id],
			detail: details.get(id),
		});
		return {
			moving,
			manager,
			topLevel,
			overridden,
			likely: likely.map(option),
			rest: rest.map(option),
		};
	}, [
		moving,
		manager,
		topLevel,
		overridden,
		likely,
		rest,
		candidates,
		ids,
		titles,
		activityAt,
		displayStates,
	]);
}
