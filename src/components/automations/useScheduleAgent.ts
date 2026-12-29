import { useAgentTitle } from "@/components/agents/useAgentTitle";
import {
	type ScheduleAgentState,
	scheduleAgent,
	scheduleAgentState,
} from "@/lib/automations/scheduleAgent";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

/** Resolves the schedule template's project and account display names for
 * status copy without coupling presentational components directly to the store. */
export function useScheduleTemplateLabels(schedule: AutomationSchedule): {
	readonly account?: string;
	readonly project?: string;
} {
	const projects = useStore((state) => state.projects);
	const accounts = useStore((state) => state.accounts);
	const templateProjectId = schedule.runTemplate?.projectId;
	const project = templateProjectId
		? (projects.find((p) => p.id === templateProjectId)?.name ??
			templateProjectId)
		: undefined;
	const execProfile = schedule.runTemplate?.executionProfile;
	const account =
		execProfile?.kind === "credential_reference"
			? (accounts.find((a) => a.id === execProfile.reference_id)?.name ??
				execProfile.reference_id)
			: t("common.default");
	return { account, project };
}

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
