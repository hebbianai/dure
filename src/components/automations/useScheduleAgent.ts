import { useAgentTitle } from "@/components/agents/useAgentTitle";
import {
	type ScheduleAgentState,
	scheduleAgent,
	scheduleAgentState,
} from "@/lib/automations/scheduleAgent";
import { useStore } from "@/store";

/** The agent a schedule sends its prompt to, as this window knows it: what to
 * call it (the title its rows have in this app, or its ID where this app has
 * no agent with that ID on the schedule's backend) and how it stands. A
 * schedule that starts agents has neither. */
export function useScheduleAgent(
	agentId: string | undefined,
	profileId: string,
): { readonly name?: string; readonly state?: ScheduleAgentState } {
	const agent = useStore((state) =>
		agentId === undefined
			? undefined
			: scheduleAgent(state, agentId, profileId),
	);
	const activity = useStore(
		(state) => agent && state.agentActivity[agent.id],
	);
	const projects = useStore((state) => state.projects);
	const name = useAgentTitle(agent) ?? agentId;
	return agentId === undefined
		? {}
		: { name, state: scheduleAgentState(agent, activity, projects) };
}
