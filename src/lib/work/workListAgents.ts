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
	const named = new Map<string, Agent[]>();
	for (const agent of agents) named.set(agent.id, [...(named.get(agent.id) ?? []), agent]);
	// A worker's lead runs on the worker's own backend or, for a server's
	// worker, on this computer (#2823); never on another server. The relation
	// names it by its id alone: where both have an agent of that id, the id
	// doesn't say which, and the list claims neither.
	const leadOf = (profile: string, manager: string | undefined) => {
		const those = manager === undefined ? [] : (named.get(manager) ?? []);
		const own = those.find((agent) => backendProfileOf(agent) === profile);
		const here = those.find((agent) => backendProfileOf(agent) === LOCAL_BACKEND_PROFILE);
		return profile === LOCAL_BACKEND_PROFILE || !(own && here) ? (own ?? here) : undefined;
	};
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(id);
		const profile = backendProfileOf(app);
		const manager = relations.managerOf(id);
		const lead = leadOf(profile, manager);
		return {
			id, app, profile,
			managed: manager !== undefined,
			...(lead === undefined ? {} : { lead: agentKey(backendProfileOf(lead), lead.id) }),
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
			...(app.startedAtMs === undefined ? {} : { startedAt: app.startedAtMs }),
		};
	});
}
