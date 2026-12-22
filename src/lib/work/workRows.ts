// Work's list (#2651) read from the app's stores outside React, from the
// same functions and inputs as the screen's (`useWorkConversations`): the
// menu bar item (#3098) and the CLI's Work list (`cliWorkList.ts`) read it
// here.
import { agentsActivityAt } from "@/lib/agents/agentActivityTimes";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import { type NeedsPersonMap, sameNeedsPersonMap } from "@/lib/agents/needsPerson";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	type ListAgent,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
	workRowName,
} from "@/lib/work/conversationList";
import { workListAgents } from "@/lib/work/workListAgents";
import { workNeedsPerson } from "@/lib/work/workNeedsPerson";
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
	return workConversationList(
		workListAgents(
			state.agents,
			agentRelationsOfState(state),
			readWorkNeedsPerson(),
			useAgentAttention.getState().displayStates,
			agentsActivityAt(state.agents, state.sessionActivity),
			state.pinnedPanes,
		),
		directs,
		startedRowKey(useWorkNewStore.getState()),
	);
}

let workNeedsCache: {
	needs?: NeedsPersonMap;
	rows?: readonly DirectConversation[];
	read?: boolean;
	value?: NeedsPersonMap;
} = {};

/** The needs-person map as Work holds it (`workNeedsPerson`), over the
 * conversations the direct list last read: what Work's rows wait on, and so
 * what the counts that lead to them count. Until the list has read a
 * backend, it can't say whose words came last, and every exit counts, so no
 * count misses one. The same map until any of those changes. */
export function readWorkNeedsPerson(): NeedsPersonMap {
	const needs = readNeedsPerson();
	const { rows, sources } = directConversations().getState();
	const read = sources.some((source) => source.state !== "reading");
	const cache = workNeedsCache;
	if (cache.value && cache.needs === needs && cache.rows === rows && cache.read === read) return cache.value;
	const next = read ? workNeedsPerson(needs, rows) : needs;
	// The conversations are read again with every change of the list.
	const value = workNeedsCache.value && sameNeedsPersonMap(workNeedsCache.value, next) ? workNeedsCache.value : next;
	workNeedsCache = { needs, rows, read, value };
	return value;
}

/** What the list calls a row (`workRowName`), as the stores hold it now. */
export function readWorkRowName(row: WorkConversationRow<ListAgent & { app?: Agent }>): string {
	const app = row.agent?.app;
	return workRowName(row, app && agentTitle(app, useStore.getState()));
}
