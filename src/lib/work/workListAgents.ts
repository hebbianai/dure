import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentPinOrder } from "@/lib/agents/agentPin";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentKey, type ListAgent } from "@/lib/work/conversationList";
import type { PinnedPanes } from "@/lib/workspace/pane/panePin";
import type { Agent } from "@/types";

/** The menu and CLI use the same backend identity and list membership.
 * Activity times order rows in the visible list and, with `restingSince`,
 * say how long one without a conversation has been quiet. */
export function workListAgents(
	agents: readonly Agent[],
	relations: AgentRelations,
	needsPerson: NeedsPersonMap,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	activityTimes: ReadonlyMap<Agent, number> | undefined,
	pins: PinnedPanes,
	restingSince: Readonly<Record<string, number>>,
) {
	const named = new Map<string, Agent[]>();
	for (const agent of agents) named.set(agent.id, [...(named.get(agent.id) ?? []), agent]);
	// A worker's lead runs on the worker's own backend or, for a server's
	// worker, on this computer (#2823); never on another server. The relation
	// names it by its id alone: where both have an agent of that id, the id
	// doesn't say which, and the list claims neither.
	const leadOf = (profile: string, manager: string | undefined) => {
		const those = manager === undefined ? [] : (named.get(manager) ?? []);
		const own = those.find((agent) => agentBackendProfileId(agent) === profile);
		const here = those.find((agent) => agentBackendProfileId(agent) === LOCAL_BACKEND_PROFILE);
		return profile === LOCAL_BACKEND_PROFILE || !(own && here) ? (own ?? here) : undefined;
	};
	// A pinned agent's place among the pinned ones: the order they were
	// pinned in.
	const pinnedAt = agentPinOrder(pins);
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(app);
		const profile = agentBackendProfileId(app);
		const manager = relations.managerOf(id);
		const lead = leadOf(profile, manager);
		const pinned = pinnedAt(app);
		return {
			id, app, profile,
			...(pinned === undefined ? {} : { pinned }),
			managed: manager !== undefined,
			...(lead === undefined ? {} : { lead: agentKey(agentBackendProfileId(lead), lead.id) }),
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
			...(restingSince[id] === undefined ? {} : { restingSince: restingSince[id] }),
			...(app.startedAtMs === undefined ? {} : { startedAt: app.startedAtMs }),
		};
	});
}
