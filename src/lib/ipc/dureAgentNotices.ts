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
import { asRecord as record } from "@/lib/payloadGuards";
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";

/** The agent a notice is from, as the backend's records name it. */
interface DureAgentNoticeSenderV1 {
	readonly agentId: string;
	/** The key the phone lists it under: its bound session in a terminal,
	 * its own id on chat. */
	readonly key: string;
	readonly name: string;
	readonly project?: string;
}

/** One notice (`dure notify`) the backend admitted, as this app is told it.
 * `subscriber` is who this app is on the feed now: its answer goes under it. */
export interface DureAgentNoticeV1 {
	readonly kind: "notice";
	readonly id: string;
	readonly text: string;
	readonly subscriber: string;
	readonly sender: DureAgentNoticeSenderV1 | null;
	/** The conversation an agent's notice is kept in, as its message to the
	 * person (#2651); none for one that was not kept. */
	readonly kept: ChatMessagePlace | null;
}

export type DureAgentNoticeEventV1 =
	| DureAgentNoticeV1
	/** The feed opened again: notices sent while it was closed are gone. */
	| { kind: "resync" }
	| { kind: "error"; error: DureBackendRequestError };

/** A notice's or a subscriber's id: the backend's push-id alphabet. */
const TOKEN = /^[A-Za-z0-9._:+-]{1,64}$/;
/** An agent's id or its phone key, as the backend's domain ids are. */
const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;

/** The sender as the backend names it. One out of shape is read as no sender:
 * the notice is still shown, as from a command. */
function sender(value: unknown): DureAgentNoticeSenderV1 | null {
	const candidate = record(value);
	if (
		!candidate ||
		typeof candidate.agentId !== "string" ||
		!DOMAIN_ID.test(candidate.agentId) ||
		typeof candidate.key !== "string" ||
		!DOMAIN_ID.test(candidate.key) ||
		typeof candidate.name !== "string" ||
		(candidate.project !== undefined && typeof candidate.project !== "string")
	) {
		return null;
	}
	return {
		agentId: candidate.agentId,
		key: candidate.key,
		name: candidate.name,
		...(typeof candidate.project === "string"
			? { project: candidate.project }
			: {}),
	};
}

/** Where the backend says a notice is kept. One out of shape is read as not
 * kept: the notice is still shown. */
function kept(value: unknown): ChatMessagePlace | null {
	const place = record(value);
	if (
		!place ||
		typeof place.organizationId !== "string" ||
		!DOMAIN_ID.test(place.organizationId) ||
		typeof place.conversation !== "string" ||
		!DOMAIN_ID.test(place.conversation)
	) {
		return null;
	}
	return {
		organization: place.organizationId,
		conversation: place.conversation,
	};
}

/** One event of the feed, or `undefined` when it breaks the feed's shape. */
function parseDureAgentNoticeEvent(
	event: Record<string, unknown>,
): Exclude<DureAgentNoticeEventV1, { kind: "error" }> | undefined {
	if (event.resync === true && event.notice === undefined) {
		return { kind: "resync" };
	}
	const notice = record(event.notice);
	if (
		event.resync !== undefined ||
		!notice ||
		typeof notice.id !== "string" ||
		!TOKEN.test(notice.id) ||
		typeof notice.text !== "string" ||
		typeof event.subscriber !== "string" ||
		!TOKEN.test(event.subscriber)
	) {
		return undefined;
	}
	const from = sender(notice.sender);
	return {
		kind: "notice",
		id: notice.id,
		text: notice.text,
		subscriber: event.subscriber,
		sender: from,
		kept: kept(notice.kept),
	};
}

/** The backend's notices: phone_hub.notices.subscribe, under the phone hub's
 * capability (crates/dure-app/control-plane/src/phone_hub/notices.rs). */
const AGENT_NOTICES: DureBackendFeedV1<
	Exclude<DureAgentNoticeEventV1, { kind: "error" }>
> = {
	operation: "phone_hub.notices.subscribe",
	capability: "phone_hub.v1",
	topic: "phone_hub.notices",
	subscriptionPrefix: "agent-notices",
	opening: (result) =>
		result.schemaVersion === 1 && typeof result.subscriber === "string"
			? []
			: undefined,
	event: parseDureAgentNoticeEvent,
	contractError: () =>
		new DureBackendRequestError(
			"agent_notices_response_invalid",
			t("ipc.agentNotices.invalidResponse"),
			{ kind: "contract" },
		),
	transportFailure: (cause) =>
		dureBackendInvokeFailure(
			cause,
			"agent_notices_transport_failed",
			"ipc.agentNotices.requestFailed",
		),
};

/** Subscribe to the notices of one backend profile. Resolves to `null` when
 * that backend predates the phone hub or does not take notices now. */
export async function subscribeDureAgentNotices(
	profileId: string,
	onEvent: (event: DureAgentNoticeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	try {
		return await subscribeDureBackendFeed(
			AGENT_NOTICES,
			profileId,
			onEvent,
			options,
		);
	} catch (error) {
		// Notices are off there: the watch asks again later, with backoff.
		if (
			error instanceof DureBackendRequestError &&
			error.code === "backend_operation_unsupported"
		) {
			return null;
		}
		throw error;
	}
}
