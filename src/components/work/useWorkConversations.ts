import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import {
	agentKey,
	shownWorkRow,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
} from "@/lib/work/conversationList";
import type { AppAgent } from "@/lib/work/directConversationView";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import {
	backendProfileOf,
	startedRowKey,
	type WorkListAgent,
	workListAgents,
	workRowName,
} from "@/lib/work/workRows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export type WorkRow = WorkConversationRow<WorkListAgent>;

/** The new Work screen's one list (#2651), over the person's conversations
 * with their agents on every backend and the agents this app runs, and the
 * row it shows (`shownWorkRow`). */
export function useWorkConversations(): WorkConversationList<WorkListAgent> & {
	selected: WorkRow | undefined;
	/** A conversation asked for is not in the list yet while a backend is
	 * still read. */
	waiting: boolean;
} {
	const direct = useDirectConversations();
	const agents = useStore((state) => state.agents);
	const relations = useAgentRelations();
	const needsPerson = useNeedsPerson();
	const displayStates = useAgentAttention((state) => state.displayStates);
	const activityTimes = useAgentsActivityAt(agents);
	const startedKey = startedRowKey(useWorkNewStore((state) => state.started));
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const list = useMemo(
		() =>
			workConversationList(
				workListAgents(agents, { relations, needsPerson, displayStates, activityTimes }),
				direct.rows,
				startedKey,
			),
		[agents, relations, needsPerson, displayStates, activityTimes, direct.rows, startedKey],
	);
	// One that search found stays the one that shows, though the list
	// leaves it out.
	const { row: selected, waiting } = shownWorkRow(list, {
		chosen,
		opening,
		organizationOf: (profile) => directConversations().workspaceOf(profile)?.organization,
		reading: direct.sources.length === 0 || direct.sources.some(({ state }) => state === "reading"),
	});
	return { ...list, selected, waiting };
}

/** The key of the row of one of the app's agents. */
export function workRowKeyOf(agent: Agent): string {
	return agentKey(backendProfileOf(agent), agent.id);
}

/** What a row calls its agent (`workRowName`). */
export function useRowName(row: WorkRow | undefined): string {
	return workRowName(row, useAgentTitle(row?.agent?.app));
}

/** The name of the project an agent works in. */
export function useAgentProjectName(agent: Agent | undefined): string | undefined {
	return useStore((state) =>
		agent ? state.projects.find((each) => each.id === agent.projectId)?.name : undefined,
	);
}

/** The app's title and provider of each of its agents on the backend
 * `profile`, by its id there. Re-renders when one of those titles changes. */
export function useBackendAgents(profile: string): ReadonlyMap<string, AppAgent> {
	const agents = useStore((state) => state.agents);
	const there = useMemo(() => agents.filter((agent) => backendProfileOf(agent) === profile), [agents, profile]);
	// A provider-reported title re-renders the reader, as useAgentTitle.
	useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const titles = useStore(useShallow((state) => there.map((agent) => agentTitle(agent, state))));
	return useMemo(
		() =>
			new Map(there.map((agent, index): [string, AppAgent] => [agent.id, { provider: agent.provider, title: titles[index] }])),
		[there, titles],
	);
}
