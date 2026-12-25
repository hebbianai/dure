import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { useStore } from "@/store";

/** What to call the agent a schedule sends its prompt to: the title its rows
 * have in this app, or its ID where this app has no agent with that ID on the
 * schedule's backend. A schedule that starts agents has none. */
export function useScheduleAgentName(
	agentId: string | undefined,
	profileId: string,
): string | undefined {
	const agent = useStore((state) => {
		if (agentId === undefined) return undefined;
		const found = resolveBackendAgentTarget(
			state.agents,
			state.projects,
			agentId,
			profileId,
		);
		return found.kind === "match" ? found.agent : undefined;
	});
	return useAgentTitle(agent) ?? agentId;
}
