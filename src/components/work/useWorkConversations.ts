import { useMemo } from "react";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import {
	type ListAgent,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
} from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

/** One of the app's agents in the list. */
export interface WorkListAgent extends ListAgent {
	app: Agent;
}

export type WorkRow = WorkConversationRow<WorkListAgent>;

/** The new Work screen's one list (#2651), over the person's conversations
 * with their agents on every backend and the agents this app runs, and the
 * row it shows. */
export function useWorkConversations(): WorkConversationList<WorkListAgent> & {
	selected: WorkRow | undefined;
} {
	const direct = useDirectConversations();
	const agents = useStore((state) => state.agents);
	const relations = useAgentRelations();
	const needsPerson = useNeedsPerson();
	const displayStates = useAgentAttention((state) => state.displayStates);
	const chosen = useWorkConversationStore((state) => state.selected);
	const list = useMemo(
		() =>
			workConversationList(
				agents.map(
					(agent): WorkListAgent => ({
						id: agent.id,
						profile: agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE,
						managed: relations.managerOf(agent.id) !== undefined,
						needsPerson: needsPerson.has(agent.id),
						ended: displayStates[agent.id] === "exited",
						app: agent,
					}),
				),
				direct.rows,
			),
		[agents, relations, needsPerson, displayStates, direct.rows],
	);
	const selected = list.rows.find((row) => row.key === chosen) ?? list.rows[0];
	return { ...list, selected };
}

/** What a row calls its agent: the app's title for it, else the name its
 * conversation gives it. */
export function useRowName(row: WorkRow | undefined): string {
	const title = useAgentTitle(row?.agent?.app);
	const party = row?.direct?.with.find((each) => each.kind === "agent");
	return title ?? party?.name ?? party?.agentId ?? "";
}

/** The name of the project an agent works in. */
export function useAgentProjectName(agent: Agent | undefined): string | undefined {
	return useStore((state) =>
		agent ? state.projects.find((each) => each.id === agent.projectId)?.name : undefined,
	);
}

/** The provider of each of the app's agents on the backend `profile`, by its
 * id there. */
export function useBackendProviders(profile: string): ReadonlyMap<string, Provider> {
	const agents = useStore((state) => state.agents);
	return useMemo(
		() =>
			new Map(
				agents.flatMap((agent): [string, Provider][] =>
					(agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE) === profile ? [[agent.id, agent.provider]] : [],
				),
			),
		[agents, profile],
	);
}
