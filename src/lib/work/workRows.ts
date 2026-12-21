// The new Work screen's rows (#2651) over the app's stores: its agents as the
// list reads them, and the name a row shows. The screen reads them through
// React (useWorkConversations); the menu bar item (#3098) reads them here,
// outside React.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { agentTitle } from "@/lib/agents/agentTitle";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentActivityTimes } from "@/lib/spaces/unopenedAgentPresentation";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	agentKey,
	type ListAgent,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
} from "@/lib/work/conversationList";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One of the app's agents in the list. */
export interface WorkListAgent extends ListAgent {
	app: Agent;
}

/** What the list reads of the app's agents beside the agents themselves. */
interface WorkListAgentFacts {
	relations: Pick<AgentRelations, "managerOf" | "managedBy">;
	/** The agents a person is needed for. */
	needsPerson: Pick<ReadonlySet<string>, "has">;
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>;
	/** When each was last active, by Agent id (agentActivityTimes). */
	activityTimes: ReadonlyMap<string, number>;
}

/** The app's agents as the list reads them. */
export function workListAgents(
	agents: readonly Agent[],
	{ relations, needsPerson, displayStates, activityTimes }: WorkListAgentFacts,
): WorkListAgent[] {
	return agents.map((agent) => {
		const activityAt = activityTimes.get(agent.id);
		return {
			id: agent.id,
			profile: backendProfileOf(agent),
			managed: relations.managerOf(agent.id) !== undefined,
			leads: relations.managedBy(agent.id).length > 0,
			needsPerson: needsPerson.has(agent.id),
			session: sessionOf(displayStates[agent.id]),
			...(activityAt === undefined ? {} : { activityAt }),
			...(agent.startedAtMs === undefined ? {} : { startedAt: agent.startedAtMs }),
			app: agent,
		};
	});
}

/** The backend that runs an agent, as a direct conversation's source names
 * it. */
export function backendProfileOf(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
}

/** An agent this window can't reach, or hasn't yet, is not called ended. */
function sessionOf(state: AgentDisplayState | undefined): ListAgent["session"] {
	if (state === "exited") return "ended";
	return state === undefined || state === "unknown" ? "unreached" : "live";
}

/** What a row calls its agent: the app's title for it (`title`), else the
 * name its conversation gives it. */
export function workRowName(
	row: WorkConversationRow<WorkListAgent> | undefined,
	title: string | undefined,
): string {
	const party = row?.direct?.with.find((each) => each.kind === "agent");
	return title ?? party?.name ?? party?.agentId ?? "";
}

/** Work's list as the stores hold it now, with the person's conversations
 * `directs`: by default as the direct list last read them, which whoever
 * reads this keeps current by holding that list's watch
 * (watchDirectConversations). */
export function readWorkConversationList(
	directs: readonly DirectConversation[] = directConversations().getState().rows,
): WorkConversationList<WorkListAgent> {
	const state = useStore.getState();
	return workConversationList(
		workListAgents(state.agents, {
			relations: agentRelationsOfState(state),
			needsPerson: readNeedsPerson(),
			displayStates: useAgentAttention.getState().displayStates,
			activityTimes: agentActivityTimes(state.agents, state.sessionActivity),
		}),
		directs,
		startedRowKey(useWorkNewStore.getState().started),
	);
}

/** The key of the row of the agent New has just started, which the list puts
 * first: the key its row has (agentKey). */
export function startedRowKey(
	started: Pick<StartedNewAgent, "profile" | "agentId"> | null | undefined,
): string | undefined {
	return started ? agentKey(started.profile, started.agentId) : undefined;
}

/** The name a row shows, as the stores hold it now. */
export function readWorkRowName(row: WorkConversationRow<WorkListAgent>): string {
	const title = row.agent ? agentTitle(row.agent.app, useStore.getState()) : undefined;
	return workRowName(row, title);
}
