// The agent a schedule sends its prompt to, as this window knows it (#3508).
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { canResumeEndedAgent } from "@/lib/sessions/managed/endedAgentResumability";
import type { Agent, AgentActivity, Project } from "@/types";

/** The agent with that ID on the schedule's backend, where this app has one. */
export function scheduleAgent(
	state: {
		readonly agents: readonly Agent[];
		readonly projects: readonly Project[];
	},
	agentId: string,
	profileId: string,
): Agent | undefined {
	const found = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		profileId,
	);
	return found.kind === "match" ? found.agent : undefined;
}

/** How that agent stands in this app for a schedule its end turned off: it
 * runs, the person can resume it here, it ended with nothing here to resume,
 * or this app doesn't list it. Only an end this app saw is one: an agent
 * whose state it does not know may run, and so may one it doesn't list
 * (`unlistedAgentListing.ts`), of which only its backend says. */
export type ScheduleAgentState = "runs" | "resumable" | "ended" | "unlisted";

export function scheduleAgentState(
	agent: Agent | undefined,
	activity: AgentActivity | undefined,
	projects: readonly Pick<Project, "id">[],
): ScheduleAgentState {
	if (!agent) return "unlisted";
	if (activity !== "exited") return "runs";
	return canResumeEndedAgent(agent, projects) ? "resumable" : "ended";
}
