import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import type { GoOn } from "@/components/agents/chat/useGoOn";
import { groupsWithRoom, useGoOnWithModel } from "@/components/agents/chat/useGoOnWithModel";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import type { Agent } from "@/types";

/** Work's press to go on with a model that has room, on a stopped agent's card
 * and in its Chat beside it: with the launch settings Work's box reads, only
 * where a group has room. */
export function useWorkGoOnWithModel(
	agent: Agent,
	limit: FailureLimit | undefined,
	goOn: GoOn | undefined,
): ChatTurnFailureRecovery["goOnWithModel"] {
	const settings = useWorkLaunchSelection(agent, groupsWithRoom(limit) !== undefined);
	return useGoOnWithModel({ provider: agent.provider, limit, goOn, ...settings });
}
