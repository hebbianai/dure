import { t } from "@/lib/i18n";
import {
	DureBackendRequestError,
	dureBackendInvokeFailure,
} from "@/lib/ipc/dureBackend";
import {
	type DureBackendFeedOptionsV1,
	type DureBackendFeedSubscriptionV1,
	type DureBackendFeedV1,
	subscribeDureBackendFeed,
} from "@/lib/ipc/dureBackendFeed";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";

export type DureAgentRuntimeChangeEventV1 =
	/** These Agents' runtime changed on the backend, by any client. */
	| { kind: "changed"; agentIds: string[] }
	/** Changes may have been missed: every Agent on the backend may have
	 * changed. */
	| { kind: "resync" }
	/** The subscription ended; nothing more arrives on it. */
	| { kind: "error"; error: DureBackendRequestError };

function contractError() {
	return new DureBackendRequestError(
		"agent_runtime_changes_response_invalid",
		t("ipc.agentRuntime.invalidResponse"),
		{ kind: "contract" },
	);
}

/** The backend subscription that names each Agent whose runtime another
 * client changed, such as a rehost from the CLI. */
const AGENT_RUNTIME_CHANGES_FEED: DureBackendFeedV1<
	Exclude<DureAgentRuntimeChangeEventV1, { kind: "error" }>
> = {
	operation: "agent_runtime.changes.subscribe",
	capability: "agent_runtime.changes.v1",
	topic: "agent_runtime.changes",
	subscriptionPrefix: "agent-runtime-changes",
	opening: (result) => (result.schemaVersion === 1 ? [] : undefined),
	event: (event) => {
		if (event.resync === true && event.agentIds === undefined) {
			return { kind: "resync" };
		}
		const agentIds = event.agentIds;
		return event.resync === undefined &&
			Array.isArray(agentIds) &&
			agentIds.every(isDureDomainIdV1)
			? { kind: "changed", agentIds }
			: undefined;
	},
	contractError,
	transportFailure: (cause) =>
		dureBackendInvokeFailure(
			cause,
			"agent_runtime_changes_transport_failed",
			t("ipc.agentRuntime.requestFailed"),
		),
};

/** Subscribe to the runtime changes of one backend profile. Resolves to
 * `null` when that backend predates the feed. */
export function subscribeDureAgentRuntimeChanges(
	profileId: string,
	onEvent: (event: DureAgentRuntimeChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureBackendFeed(
		AGENT_RUNTIME_CHANGES_FEED,
		profileId,
		onEvent,
		options,
	);
}
