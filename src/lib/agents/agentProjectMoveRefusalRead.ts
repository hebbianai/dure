import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { createAgentProjectMoveClient } from "@/lib/ipc/dureAgentProjectMove";
import type { Agent, Project } from "@/types";

/** Why the Agent's backend would refuse any move of it, or null while a move
 * may work (#3893). A backend that doesn't declare the read, or doesn't
 * answer, gives no reason to withhold the move: its preview still checks. */
export async function readAgentProjectMoveRefusal(
	agent: Agent,
	project: Project | undefined,
): Promise<string | null> {
	const profileId = agentRuntimeTransitionBackendProfileId(agent, project);
	if (!profileId) return null;
	try {
		return await createAgentProjectMoveClient({ profileId }).refusal(agent.id);
	} catch {
		return null;
	}
}
