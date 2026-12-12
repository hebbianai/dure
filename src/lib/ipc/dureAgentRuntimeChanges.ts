import {
	type DureAgentChangeEventV1,
	subscribeDureAgentChanges,
} from "@/lib/ipc/dureAgentChanges";
import type {
	DureBackendFeedOptionsV1,
	DureBackendFeedSubscriptionV1,
} from "@/lib/ipc/dureBackendFeed";

export type DureAgentRuntimeChangeEventV1 = DureAgentChangeEventV1;

/** The backend subscription that names each Agent whose runtime another
 * client changed, such as a rehost from the CLI. */
const AGENT_RUNTIME_CHANGES = {
	operation: "agent_runtime.changes.subscribe",
	capability: "agent_runtime.changes.v1",
	topic: "agent_runtime.changes",
	subscriptionPrefix: "agent-runtime-changes",
	invalidResponseCode: "agent_runtime_changes_response_invalid",
	invalidResponseMessage: "ipc.agentRuntime.invalidResponse",
	requestFailedCode: "agent_runtime_changes_transport_failed",
	requestFailedMessage: "ipc.agentRuntime.requestFailed",
} as const;

/** Subscribe to the runtime changes of one backend profile. Resolves to
 * `null` when that backend predates the feed. */
export function subscribeDureAgentRuntimeChanges(
	profileId: string,
	onEvent: (event: DureAgentRuntimeChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(
		AGENT_RUNTIME_CHANGES,
		profileId,
		onEvent,
		options,
	);
}
