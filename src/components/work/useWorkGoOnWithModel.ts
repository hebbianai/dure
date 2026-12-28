import type { GoOn } from "@/components/agents/chat/useGoOn";
import { type GoOnWithModel, useGoOnWithModel } from "@/components/agents/chat/useGoOnWithModel";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import type { Agent } from "@/types";

/** Work's press to go on with a model that has room, on a stopped agent's card
 * and in its Chat beside it: with the launch settings Work's box reads, only
 * where limits are per group of models. */
export function useWorkGoOnWithModel(
	agent: Agent,
	limit: FailureLimit | undefined,
	goOn: GoOn | undefined,
	unseen?: boolean,
): GoOnWithModel | undefined {
	const settings = useWorkLaunchSelection(agent, limit?.groups !== undefined);
	return useGoOnWithModel({ agent, limit, goOn, unseen, ...settings });
}
