import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import type { ListAgent } from "@/lib/work/conversationList";
import type { Agent } from "@/types";

/** The menu and CLI use the same backend identity and list membership.
 * Activity times only order rows in the visible list. */
export function workListAgents(
	agents: readonly Agent[],
	relations: AgentRelations,
	needsPerson: NeedsPersonMap,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	activityTimes?: ReadonlyMap<Agent, number>,
) {
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(app);
		return {
			id, app, profile: agentBackendProfileId(app),
			managed: relations.managerOf(id) !== undefined,
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
			...(app.startedAtMs === undefined ? {} : { startedAt: app.startedAtMs }),
		};
	});
}
