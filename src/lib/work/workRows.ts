// Work's list (#2651) read from the app's stores outside React, from the
// same functions and inputs as the screen's (`useWorkConversations`): the
// menu bar item (#3098) and the CLI's Work list (`cliWorkList.ts`) read it
// here.
import { agentsActivityAt } from "@/lib/agents/agentActivityTimes";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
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
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Work's list as the stores hold it now, with the person's conversations
 * `directs`: by default as the direct list last read them, which whoever
 * reads this keeps current by holding that list's watch
 * (watchDirectConversations). */
export function readWorkConversationList(
	directs: readonly DirectConversation[] = directConversations().getState().rows,
): WorkConversationList<ListAgent & { app: Agent }, DirectConversation> {
	const state = useStore.getState();
	return workConversationList(
		workListAgents(
			state.agents,
			agentRelationsOfState(state),
			readNeedsPerson(),
			useAgentAttention.getState().displayStates,
			agentsActivityAt(state.agents, state.sessionActivity),
			state.pinnedPanes,
		),
		directs,
		startedRowKey(useWorkNewStore.getState()),
	);
}

/** What the list calls a row (`workRowName`), as the stores hold it now. */
export function readWorkRowName(row: WorkConversationRow<ListAgent & { app?: Agent }>): string {
	const app = row.agent?.app;
	return workRowName(row, app && agentTitle(app, useStore.getState()));
}
