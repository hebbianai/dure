import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { useCallback, useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { useWorkNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId, resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { TeamUnread } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import {
	type ListAgent,
	shownWorkRow,
	type WorkConversationRow,
	workConversationList,
	workRowName,
} from "@/lib/work/conversationList";
import type { AppAgent } from "@/lib/work/directConversationView";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { teammateQuestionsByRow } from "@/lib/work/unreadAsCounted";
import { unlistedChatWaits, waitingStarts } from "@/lib/work/workNeedsPerson";
import { workListAgents } from "@/lib/work/workListAgents";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { organizeWorkRows, repositoryProject } from "@/lib/work/workSections";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One of the app's agents in the list. */
export interface WorkListAgent extends ListAgent {
	app: Agent;
}

export type WorkRow = WorkConversationRow<WorkListAgent, DirectConversation>;

type WorkBaseList = ReturnType<
	typeof workConversationList<WorkListAgent, DirectConversation>
>;

let baseCache:
	| {
			agents: readonly Agent[];
			pins: unknown;
			relations: unknown;
			needsPerson: unknown;
			displayStates: unknown;
			restingSince: unknown;
			activityTimes: unknown;
			directRows: readonly DirectConversation[];
			startedKey: string | undefined;
			starts: unknown;
			waits: unknown;
			unlistedWaits: ReadonlySet<string>;
			teammateQuestions?: TeamUnread["teammateQuestions"];
			result: WorkBaseList;
	  }
	| undefined;

let unlistedWaitsCache:
	| {
			tiers: unknown;
			directRows: readonly DirectConversation[];
			agents: readonly Agent[];
			value: ReadonlySet<string>;
	  }
	| undefined;

function readUnlistedWaits(): ReadonlySet<string> {
	const { structuredAgentRuntimeTiers: tiers, agents } = useStore.getState();
	const directRows = directConversations().getState().rows;
	if (
		unlistedWaitsCache &&
		unlistedWaitsCache.tiers === tiers &&
		unlistedWaitsCache.directRows === directRows &&
		unlistedWaitsCache.agents === agents
	) {
		return unlistedWaitsCache.value;
	}
	const next = unlistedChatWaits(tiers, directRows, agents);
	const previous = unlistedWaitsCache?.value;
	const value =
		previous &&
		previous.size === next.size &&
		[...previous].every((key) => next.has(key))
			? previous
			: next;
	unlistedWaitsCache = { tiers, directRows, agents, value };
	return value;
}

function subscribeUnlistedWaits(listener: () => void): () => void {
	const stopStore = useStore.subscribe(listener);
	const stopDirect = directConversations().subscribe(listener);
	return () => {
		stopStore();
		stopDirect();
	};
}

let organizedCache:
	| {
			base: WorkBaseList;
			choices: unknown;
			projects: unknown;
			sshHosts: unknown;
			result: WorkBaseList & ReturnType<typeof organizeWorkRows<WorkRow>>;
	  }
	| undefined;

/** The new Work screen's one list (#2651), over the person's conversations
 * with their agents on every backend and the agents this app runs, and the
 * row it shows (`shownWorkRow`). */
export function useWorkConversations() {
	const direct = useDirectConversations();
	const pins = useStore((state) => state.pinnedPanes);
	const agents = useStore((state) => state.agents);
	const relations = useAgentRelations();
	// What Work's rows wait on: an exit only while the person's message waits
	// for the agent (#3407), as the counts that lead here read it.
	const needsPerson = useWorkNeedsPerson();
	const displayStates = useAgentAttention(listedDisplayStates);
	const restingSince = useAgentAttention((state) => state.restingSince);
	const activityTimes = useAgentsActivityAt(agents);
	const startedKey = useWorkNewStore(startedRowKey);
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const starts = useFailedStarts((state) => state.starts);
	const waits = useFailedStarts((state) => state.waits);
	const teammateQuestions = useTeamUnread((state) => state.teammateQuestions);
	const unlistedWaits = useSyncExternalStore(
		subscribeUnlistedWaits,
		readUnlistedWaits,
		readUnlistedWaits,
	);
	const base = useMemo(() => {
		if (
			baseCache &&
			baseCache.agents === agents &&
			baseCache.pins === pins &&
			baseCache.relations === relations &&
			baseCache.needsPerson === needsPerson &&
			baseCache.displayStates === displayStates &&
			baseCache.restingSince === restingSince &&
			baseCache.activityTimes === activityTimes &&
			baseCache.directRows === direct.rows &&
			baseCache.startedKey === startedKey &&
			baseCache.starts === starts &&
			baseCache.waits === waits &&
			baseCache.teammateQuestions === teammateQuestions &&
			baseCache.unlistedWaits === unlistedWaits
		) {
			return baseCache.result;
		}
		const result = workConversationList(
			workListAgents(agents, relations, needsPerson, displayStates, activityTimes, pins, restingSince),
			direct.rows,
			startedKey,
			waitingStarts({ starts, waits }, direct.rows, agents),
			starts,
			unlistedWaits,
			teammateQuestionsByRow(teammateQuestions),
		);
		baseCache = {
			agents,
			pins,
			relations,
			needsPerson,
			displayStates,
			restingSince,
			activityTimes,
			directRows: direct.rows,
			startedKey,
			starts,
			waits,
			unlistedWaits,
			teammateQuestions,
			result,
		};
		return result;
	}, [agents, pins, relations, needsPerson, displayStates, restingSince, activityTimes, direct.rows, startedKey, starts, waits, unlistedWaits, teammateQuestions]);
	const choices = useWorkListChoices();
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const projectOf = useCallback(
		(row: WorkRow) => repositoryProject(projects, row.agent?.app.projectId, sshHosts),
		[projects, sshHosts],
	);
	const list = useMemo(() => {
		if (
			organizedCache &&
			organizedCache.base === base &&
			organizedCache.choices === choices &&
			organizedCache.projects === projects &&
			organizedCache.sshHosts === sshHosts
		) {
			return organizedCache.result;
		}
		const result = { ...base, ...organizeWorkRows(base, choices, projectOf) };
		organizedCache = { base, choices, projects, sshHosts, result };
		return result;
	}, [base, choices, projects, sshHosts, projectOf]);
	// One that search found stays the one that shows, though the list
	// leaves it out.
	const { row: selected, waiting } = shownWorkRow(list, {
		chosen,
		opening,
		organizationOf: (profile) => directConversations().workspaceOf(profile)?.organization,
		reading: direct.sources.length === 0 || direct.sources.some(({ state }) =>
			state === "reading" || state === "waiting" || state === "busy"),
	});
	return { ...list, choices, projectOf, selected, waiting, direct };
}

export { workRowKeyOf };

/** Work and the agent's pane share the pin on its backend. */
export function setWorkRowPinned(row: WorkRow, pinned: boolean): void {
	if (row.agent) useStore.getState().setAgentPinned(row.agent.profile, row.agent.id, pinned);
}

/** What a row calls its agent: the app's title for it, else the name its
 * conversation gives it. */
export function useRowName(row: WorkRow | undefined): string {
	return workRowName(row, useAgentTitle(row?.agent?.app));
}

/** A reader can be on another project, but only a local, present agent
 * can receive a message about this computer's review. */
export function useWorkReaderKey(readerId: string): string | undefined {
	const display = useAgentAttention((state) => listedDisplayStates(state)[readerId]);
	return useStore(({ agents, projects, agentActivity }) => {
		if ((display ?? agentActivity[readerId]) === "exited") return;
		const match = resolveBackendAgentTarget(agents, projects, readerId, "local");
		return match.kind === "match" ? workRowKeyOf(match.agent) : undefined;
	});
}

/** The agent's own checkout, including its host when it runs on a server. */
export function useWorkAgentProject(agent: Agent | undefined) {
	return useStore((state) =>
		agent ? state.projects.find((each) => each.id === agent.projectId) : undefined,
	);
}

/** Follow the shown session's completed turns without subscribing to every output revision. */
export function useWorkCompletedTurns(sessionId: string | undefined) {
	return useStore((state) => sessionId ? state.sessionAgentRuntimeState[sessionId]?.turnCompletedCount : undefined);
}

export function useAgentProjectName(agent: Agent | undefined): string | undefined {
	return useWorkAgentProject(agent)?.name;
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
