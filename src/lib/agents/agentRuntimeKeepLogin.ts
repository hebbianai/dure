import {
	EXPLICIT_RUNTIME_INSPECTION_LIMIT,
	observeRuntimeChange,
} from "@/lib/agents/agentRuntimeConvergence";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import type {
	AgentRuntimeInteractionProfileV1,
	DureAgentRuntimeClient,
	DureAgentRuntimeTransitionIntentV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { asRecord } from "@/lib/payloadGuards";
import type { AgentRuntimeChange } from "../../../cli/lib/contracts/agent-runtime.mjs";

/** A switch that waits, as the person saw it, and the login they chose. */
export interface KeepLoginRequest {
	readonly agentId: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly waiting: DureAgentRuntimeTransitionIntentV1;
	readonly targetCredentialId: string | null | undefined;
}

/** The request that ends the switch `waiting` by keeping the login the agent
 * still runs on, as #3836 admits it: that exact switch, the source's own
 * login and mode, no restart. Undefined when the chosen login isn't that
 * one: a pick that asked to stay never becomes a switch. */
export function keepLoginRequest({
	agentId,
	routeAuthority,
	waiting,
	targetCredentialId,
}: KeepLoginRequest) {
	const source = waiting.sourceExecutionProfile;
	if (
		waiting.state !== "transitioning" ||
		waiting.stage !== "admitted" ||
		source.kind !== "credential_reference" ||
		source.reference_id !== targetCredentialId
	)
		return undefined;
	return {
		agentId,
		targetInteractionProfile: waiting.sourceInteractionProfile,
		expectedSourceRevision: waiting.sourceSelectionRevision,
		expectedOperationId: waiting.operationId,
		expectedJournalRevision: waiting.journalRevision,
		targetExecutionProfile: source,
		routeAuthority,
	} as const;
}

/** Kept: the agent runs on its source's login and mode at the source's
 * revision, read once an answer was lost. */
function keptLogin(
	sourceRevision: number,
	interactionProfile: AgentRuntimeInteractionProfileV1,
	source: Extract<AgentExecutionProfileV1, { kind: "credential_reference" }>,
): AgentRuntimeChange {
	return {
		sourceRevision,
		ours: () => false,
		done: ({ receipt }) => {
			const profile = asRecord(receipt.executionProfile);
			return (
				receipt.selectionRevision === sourceRevision &&
				asRecord(receipt.authority)?.interactionProfile ===
					interactionProfile &&
				profile?.kind === source.kind &&
				profile.reference_id === source.reference_id &&
				profile.credential_generation === source.credential_generation
			);
		},
	};
}

/** Sends `request` and, when its answer is lost, reads whether the agent
 * stayed. */
export async function keepLogin(
	client: Pick<DureAgentRuntimeClient, "transition" | "inspectChange">,
	request: NonNullable<ReturnType<typeof keepLoginRequest>>,
) {
	try {
		return await client.transition(request);
	} catch (error) {
		return await observeRuntimeChange(
			client,
			request,
			keptLogin(
				request.expectedSourceRevision,
				request.targetInteractionProfile,
				request.targetExecutionProfile,
			),
			error,
			EXPLICIT_RUNTIME_INSPECTION_LIMIT,
		);
	}
}
