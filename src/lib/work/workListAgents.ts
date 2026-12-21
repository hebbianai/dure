import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentKey, type ListAgent } from "@/lib/work/conversationList";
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
	// The relation names a manager by its id alone. Where two backends have an
	// agent of that id, the worker's own backend's is meant.
	const named = new Map<string, Agent[]>();
	for (const agent of agents) named.set(agent.id, [...(named.get(agent.id) ?? []), agent]);
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(id);
		const profile = backendProfileOf(app);
		const manager = relations.managerOf(id);
		const those = manager === undefined ? [] : (named.get(manager) ?? []);
		const lead = those.find((agent) => backendProfileOf(agent) === profile) ?? those[0];
		return {
			id, app, profile,
			managed: manager !== undefined,
			...(lead === undefined ? {} : { lead: agentKey(backendProfileOf(lead), lead.id) }),
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
		};
	});
}
