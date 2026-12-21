import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { ListAgent } from "@/lib/work/conversationList";
import type { Agent } from "@/types";

export function backendProfileOf(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
}

/** The menu and CLI use the same backend identity and list membership.
 * Activity times only order rows in the visible list. */
export function workListAgents(
	agents: readonly Agent[],
	relations: AgentRelations,
	needsPerson: NeedsPersonMap,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	activityTimes?: ReadonlyMap<string, number>,
) {
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(id);
		const manager = relations.managerOf(id);
		return {
			id, app, profile: backendProfileOf(app),
			managed: manager !== undefined,
			...(manager === undefined ? {} : { manager }),
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
		};
	});
}
