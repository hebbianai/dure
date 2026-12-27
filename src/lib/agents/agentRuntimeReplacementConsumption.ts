import {
	EXPLICIT_RUNTIME_INSPECTION_LIMIT,
	observeRuntimeConvergence,
} from "@/lib/agents/agentRuntimeConvergence";
import {
	agentRuntimeReplacementResultMatches,
	type PreparedAgentRuntimeReplacementTargetV1,
} from "@/lib/agents/agentRuntimeReplacementTarget";
import type {
	createDureAgentRuntimeClient,
	DureAgentRuntimeRepairIntentV1,
	DureAgentRuntimeTransitionResultV1,
} from "@/lib/ipc/dureAgentRuntime";

/** Sends a repair's replacement and takes its receipt only when it names the
 * planned target, reading the runtime once more when the answer is lost. */
export async function consumeRuntimeReplacement(
	client: ReturnType<typeof createDureAgentRuntimeClient>,
	required: DureAgentRuntimeRepairIntentV1,
	plan: PreparedAgentRuntimeReplacementTargetV1,
	request: () => Promise<DureAgentRuntimeTransitionResultV1>,
	checkpoint: () => void,
	assertSelectedAuthority?: () => Promise<void>,
): Promise<DureAgentRuntimeTransitionResultV1> {
	if (assertSelectedAuthority) await assertSelectedAuthority();
	checkpoint();
	try {
		const receipt = await request();
		// Workspace repair needs both the durable replacement lineage and the
		// authoritative workspace relation before projecting success.
		const result = required.workspaceMovePlan
			? await client.inspectExact(required.agentId, required.routeAuthority)
			: receipt;
		checkpoint();
		if (!("selectionRevision" in result))
			throw new Error("client_agent_runtime_transition_conflict");
		if (!agentRuntimeReplacementResultMatches(required, plan, result)) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		return result;
	} catch (error) {
		const converged = await observeRuntimeConvergence(
			{
				inspect: () =>
					client.inspectExact(required.agentId, required.routeAuthority),
			},
			required.agentId,
			{ maxInspections: EXPLICIT_RUNTIME_INSPECTION_LIMIT },
		).catch(() => undefined);
		if (
			converged?.state === "stable" &&
			agentRuntimeReplacementResultMatches(required, plan, converged)
		) {
			checkpoint();
			return converged;
		}
		throw error;
	}
}
