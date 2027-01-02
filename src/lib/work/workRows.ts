// Work's list (#2651) read from the app's stores outside React, from the
// same functions and inputs as the screen's (`useWorkConversations`): the
// menu bar item (#3098) and the CLI's Work list (`cliWorkList.ts`) read it
// here.
import { agentsActivityAt } from "@/lib/agents/agentActivityTimes";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import { type NeedsPersonMap, sameNeedsPersonMap } from "@/lib/agents/needsPerson";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation, DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import {
	type ListAgent,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
	workRowName,
} from "@/lib/work/conversationList";
import { workListAgents } from "@/lib/work/workListAgents";
import { teammateQuestionsByRow } from "@/lib/work/unreadAsCounted";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { unlistedChatWaits, waitingStarts, workNeedsPerson } from "@/lib/work/workNeedsPerson";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Work's list as the stores hold it now, with the person's conversations
 * `directs`: by default as the direct list last read them, which whoever
 * reads this keeps current by holding that list's watch
 * (watchDirectConversations). Its agents wait as the counts that lead here
 * read them (`readWorkNeedsPerson`). */
export function readWorkConversationList(
	directs: readonly DirectConversation[] = directConversations().getState().rows,
): WorkConversationList<ListAgent & { app: Agent }, DirectConversation> {
	const state = useStore.getState();
	const failed = useFailedStarts.getState();
	return workConversationList(
		workListAgents(
			state.agents,
			agentRelationsOfState(state),
			readWorkNeedsPerson(),
			listedDisplayStates(useAgentAttention.getState()),
			agentsActivityAt(state.agents, state.sessionActivity),
			state.pinnedPanes,
			useAgentAttention.getState().restingSince,
		),
		directs,
		startedRowKey(useWorkNewStore.getState()),
		waitingStarts(failed, directs, state.agents),
		failed.starts,
		unlistedChatWaits(state.structuredAgentRuntimeTiers, directs, state.agents),
		teammateQuestionsByRow(useTeamUnread.getState().teammateQuestions),
	);
}

let workNeedsCache: {
	needs?: NeedsPersonMap;
	rows?: readonly DirectConversation[];
	sources?: DirectConversationsState["sources"];
	agents?: readonly Agent[];
	starts?: ReturnType<typeof useFailedStarts.getState>["starts"];
	waits?: ReturnType<typeof useFailedStarts.getState>["waits"];
	value?: NeedsPersonMap;
} = {};

/** The needs-person map as Work holds it (`workNeedsPerson`), over the
 * conversations the direct list last read: what Work's rows wait on, and so
 * what the counts that lead to them count. A backend the list hasn't read
 * can't say whose words came last: its agents' exits count, so no count
 * misses one. It has read a backend once it is ready, or while it holds what
 * it read there before; one too old to keep what its agents say tells
 * nothing. A backend the list doesn't name (one it reads through another
 * name for that server) is read once the list has read any. The same map
 * until any of those changes. */
export function readWorkNeedsPerson(): NeedsPersonMap {
	const needs = readNeedsPerson();
	const { rows, sources } = directConversations().getState();
	const { agents } = useStore.getState();
	const { starts, waits } = useFailedStarts.getState();
	const cache = workNeedsCache;
	if (
		cache.value &&
		cache.needs === needs &&
		cache.rows === rows &&
		cache.sources === sources &&
		cache.agents === agents &&
		cache.starts === starts &&
		cache.waits === waits
	)
		return cache.value;
	const said = new Set(rows.map((row) => row.source.profile));
	const told = new Set(sources.map((source) => source.profile));
	const read = new Set(
		sources
			.filter((source) => source.state === "ready" || (source.state !== "old" && said.has(source.profile)))
			.map((source) => source.profile),
	);
	const notRead = (profile: string) => (told.has(profile) ? !read.has(profile) : read.size === 0);
	const unread = new Set(agents.filter((agent) => notRead(agentBackendProfileId(agent))).map((agent) => agent.id));
	const next = workNeedsPerson(needs, rows, unread, waitingStarts({ starts, waits }, rows, agents));
	// The conversations are read again with every change of the list.
	const value = workNeedsCache.value && sameNeedsPersonMap(workNeedsCache.value, next) ? workNeedsCache.value : next;
	workNeedsCache = { needs, rows, sources, agents, starts, waits, value };
	return value;
}

/** What the list calls a row (`workRowName`), as the stores hold it now. */
export function readWorkRowName(row: WorkConversationRow<ListAgent & { app?: Agent }>): string {
	const app = row.agent?.app;
	return workRowName(row, app && agentTitle(app, useStore.getState()));
}
