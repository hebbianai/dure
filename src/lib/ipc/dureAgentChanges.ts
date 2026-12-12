// A backend feed naming the Agents whose backend fact of one kind changed,
// by any client: their runtime (`agent_runtime.changes`), or who manages
// them (`agent_manager.changes`). Every such feed has the same events; a
// topic names only its operation, capability and error codes, so a new
// fact adds a topic, not a feed.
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

export type DureAgentChangeEventV1 =
	/** These Agents' fact changed on the backend, by any client. */
	| { kind: "changed"; agentIds: string[] }
	/** Changes may have been missed: every Agent on the backend may have
	 * changed. */
	| { kind: "resync" }
	/** The subscription ended; nothing more arrives on it. */
	| { kind: "error"; error: DureBackendRequestError };

/** One kind of fact's feed. */
export interface DureAgentChangeTopicV1 {
	readonly operation: string;
	readonly capability: string;
	readonly topic: string;
	/** Prefix of this window's subscription ids. */
	readonly subscriptionPrefix: string;
	readonly invalidResponseCode: string;
	readonly invalidResponseMessage: string;
	readonly requestFailedCode: string;
	readonly requestFailedMessage: string;
}

function agentChangeFeed(
	topic: DureAgentChangeTopicV1,
): DureBackendFeedV1<Exclude<DureAgentChangeEventV1, { kind: "error" }>> {
	return {
		operation: topic.operation,
		capability: topic.capability,
		topic: topic.topic,
		subscriptionPrefix: topic.subscriptionPrefix,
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
		contractError: () =>
			new DureBackendRequestError(
				topic.invalidResponseCode,
				t(topic.invalidResponseMessage),
				{ kind: "contract" },
			),
		transportFailure: (cause) =>
			dureBackendInvokeFailure(
				cause,
				topic.requestFailedCode,
				t(topic.requestFailedMessage),
			),
	};
}

/** Subscribe to one topic's changes on one backend profile. Resolves to
 * `null` when that backend predates the feed. */
export function subscribeDureAgentChanges(
	topic: DureAgentChangeTopicV1,
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureBackendFeed(
		agentChangeFeed(topic),
		profileId,
		onEvent,
		options,
	);
}
