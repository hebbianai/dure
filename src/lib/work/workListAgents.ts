import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { isAgentPinned } from "@/lib/agents/agentPin";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import type { ListAgent } from "@/lib/work/conversationList";
import type { PinnedPanes } from "@/lib/workspace/pane/panePin";
import type { Agent } from "@/types";

/** The menu and CLI use the same backend identity and list membership.
 * Activity times only order rows in the visible list. */
export function workListAgents(
	agents: readonly Agent[],
	relations: AgentRelations,
	needsPerson: NeedsPersonMap,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	activityTimes: ReadonlyMap<Agent, number> | undefined,
	pins: PinnedPanes,
) {
	return agents.map((app): ListAgent & { app: Agent } => {
		const { id } = app;
		const state = displayStates[id];
		const activityAt = activityTimes?.get(app);
		const profile = agentBackendProfileId(app);
		return {
			id, app, profile,
			pinned: isAgentPinned(pins, profile, id),
			managed: relations.managerOf(id) !== undefined,
			leads: relations.managedBy(id).length > 0,
			needsPerson: needsPerson.has(id),
			session: state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live",
			...(activityAt === undefined ? {} : { activityAt }),
			...(app.startedAtMs === undefined ? {} : { startedAt: app.startedAtMs }),
		};
	});
}
