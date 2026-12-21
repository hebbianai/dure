import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { isAgentPinned } from "@/lib/agents/agentPin";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import {
	type ListAgent,
	shownWorkRow,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
} from "@/lib/work/conversationList";
import type { AppAgent } from "@/lib/work/directConversationView";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One of the app's agents in the list. */
export interface WorkListAgent extends ListAgent {
	app: Agent;
}

export type WorkRow = WorkConversationRow<WorkListAgent>;

/** The new Work screen's one list (#2651), over the person's conversations
 * with their agents on every backend and the agents this app runs, and the
 * row it shows (`shownWorkRow`). */
export function useWorkConversations(): WorkConversationList<WorkListAgent> & {
	selected: WorkRow | undefined;
	/** A conversation asked for is not in the list yet while a backend is
	 * still read. */
	waiting: boolean;
	direct: DirectConversationsState;
} {
	const direct = useDirectConversations();
	const pins = useStore((state) => state.pinnedPanes);
	const agents = useStore((state) => state.agents);
	const relations = useAgentRelations();
	const needsPerson = useNeedsPerson();
	const displayStates = useAgentAttention((state) => state.displayStates);
	const activityTimes = useAgentsActivityAt(agents);
	const started = useWorkNewStore((state) => state.started);
	const startedKey = started ? `${started.profile}\n${started.agentId}` : undefined;
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const list = useMemo(
		() =>
			workConversationList(
				agents.map((agent): WorkListAgent => {
					const activityAt = activityTimes.get(agent);
					const profile = agentBackendProfileId(agent);
					return {
						id: agent.id,
						profile,
						pinned: isAgentPinned(pins, profile, agent.id),
						managed: relations.managerOf(agent.id) !== undefined,
						leads: relations.managedBy(agent.id).length > 0,
						needsPerson: needsPerson.has(agent.id),
						session: sessionOf(displayStates[agent.id]),
						...(activityAt === undefined ? {} : { activityAt }),
						...(agent.startedAtMs === undefined ? {} : { startedAt: agent.startedAtMs }),
						app: agent,
					};
				}),
				direct.rows,
				startedKey,
			),
		[agents, pins, relations, needsPerson, displayStates, activityTimes, direct.rows, startedKey],
	);
	// One that search found stays the one that shows, though the list
	// leaves it out.
	const { row: selected, waiting } = shownWorkRow(list, {
		chosen,
		opening,
		organizationOf: (profile) => directConversations().workspaceOf(profile)?.organization,
		reading: direct.sources.length === 0 || direct.sources.some(({ state }) => state === "reading"),
	});
	return { ...list, selected, waiting, direct };
}

export { workRowKeyOf };

/** Work and the agent's pane share the pin on its backend. */
export function setWorkRowPinned(row: WorkRow, pinned: boolean): void {
	if (row.agent) useStore.getState().setAgentPinned(row.agent.profile, row.agent.id, pinned);
}

/** An agent this window can't reach, or hasn't yet, is not called ended. */
function sessionOf(state: AgentDisplayState | undefined): ListAgent["session"] {
	if (state === "exited") return "ended";
	return state === undefined || state === "unknown" ? "unreached" : "live";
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

/** The app's title and provider of each of its agents on the backend
 * `profile`, by its id there. Re-renders when one of those titles changes. */
export function useBackendAgents(profile: string): ReadonlyMap<string, AppAgent> {
	const agents = useStore((state) => state.agents);
	const there = useMemo(() => agents.filter((agent) => agentBackendProfileId(agent) === profile), [agents, profile]);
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
