import { type AccountLimit, validAccountLimit } from "../../../cli/lib/contracts/launch-account.mjs";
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
import { asRecord as record, hasOnlyKeys, nonBlankString, nonNegativeInteger, positiveInteger } from "@/lib/payloadGuards";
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

export interface LimitNotice {
	readonly count: number;
	readonly account: string;
	readonly window: AccountLimit["window"];
	readonly scope?: { kind: "model" | "group"; name: string };
	readonly resetsAtMs?: number;
	readonly waiting?: number;
}

export function displayName(value: unknown): value is string {
	return nonBlankString(value) && Array.from(value).length <= 80 &&
		!/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(value);
}

/** A partial translation could change what the person expects at reset.
 * Ignore the entire optional explanation if any part is out of shape. */
export function validLimit(value: unknown, sender: { name: unknown; project?: unknown }): value is LimitNotice {
	const limit = record(value);
	if (!limit || !hasOnlyKeys(limit, ["count", "account", "window", "scope", "resetsAtMs", "waiting"])) return false;
	const { count, window, account, resetsAtMs, waiting } = limit;
	if (!positiveInteger(count) || count > 65535 || !displayName(account)) return false;
	if (count === 1 && (!displayName(sender.name) ||
		(sender.project !== undefined && !displayName(sender.project)))) return false;
	if (resetsAtMs === undefined) return window === "usage" && limit.scope === undefined && waiting === undefined;
	if (waiting !== undefined && (!nonNegativeInteger(waiting) || waiting > count)) return false;
	const scope = record(limit.scope);
	if (limit.scope !== undefined && (!scope || !hasOnlyKeys(scope, ["kind", "name"]) ||
		(scope.kind !== "model" && scope.kind !== "group") || typeof scope.name !== "string")) return false;
	return validAccountLimit({ window, resetsAtMs, scope: scope?.name });
}

/** Where a kept agent notice stands in Work (#2651). `seq` is present on
 *  backends that report it (`KeptAt::json`). */
interface KeptNoticePlace extends ChatMessagePlace {
	readonly seq?: number;
}

/** The exact turn an answer notice (`t.*`) was raised for, matching
 *  `AgentReadMarkV1` (`terminalEpoch`, `turns`). */
interface AnswerNoticeTurn {
	readonly terminalEpoch: string;
	readonly turns: number;
}

/** One notice (`dure notify`) the backend admitted, as this app is told it.
 * `subscriber` is who this app is on the feed now: its answer goes under it. */
export interface DureAgentNoticeV1 {
	readonly kind: "notice";
	readonly id: string;
	readonly text: string;
	readonly summaryCount?: number;
	readonly limit?: LimitNotice;
	readonly turn?: AnswerNoticeTurn;
	readonly subscriber: string;
	readonly sender: DureAgentNoticeSenderV1 | null;
	/** The conversation an agent's notice is kept in as its message (#2651). */
	readonly kept: KeptNoticePlace | null;
}

export type DureAgentNoticeEventV1 =
	| DureAgentNoticeV1
	/** The feed opened again: notices sent while it was closed are gone. */
	| { kind: "resync" }
	| { kind: "error"; error: DureBackendRequestError };

/** Whether `value` names a notice, its subscriber or a relayed sender's
 * phone key: a push id of at most 64 bytes, as the hub's `is_notice_id`. */
export function isNoticeId(value: unknown): value is string {
	return typeof value === "string" && /^[A-Za-z0-9._:+-]{1,64}$/.test(value);
}

/** Whether a notice is the answer to what the person typed at its agent
 * (#3242), by its id (`ANSWER_NOTICE_PREFIX` in `phone_hub/notices.rs`). */
export function isAnswerNotice(notice: Pick<DureAgentNoticeV1, "id">): boolean {
	return notice.id.startsWith("t.");
}

/** An agent's id, its phone key or a conversation's, as the backend's domain
 * ids are. */
function isDomainId(value: unknown): value is string {
	return (
		typeof value === "string" &&
		/^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/.test(value)
	);
}

/** The sender as the backend names it. One out of shape is read as no sender:
 * the notice is still shown, as from a command. */
function sender(value: unknown): DureAgentNoticeSenderV1 | null {
	const candidate = record(value);
	if (
		!candidate ||
		!isDomainId(candidate.agentId) ||
		!isDomainId(candidate.key) ||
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

/** Where the backend says a notice is kept; one out of shape reads as not
 * kept, and the notice is still shown. */
function kept(value: unknown): KeptNoticePlace | null {
	const { organizationId: organization, conversation, seq } = record(value) ?? {};
	return isDomainId(organization) && isDomainId(conversation)
		? {
				organization,
				conversation,
				...(positiveInteger(seq) ? { seq } : {}),
			}
		: null;
}

/** Maximum byte length of an `AgentReadMarkV1` epoch (`MAX_AGENT_READ_MARK_EPOCH_BYTES`). */
const MAX_ANSWER_TURN_EPOCH_BYTES = 512;

/** The turn an answer notice was raised for, or undefined when absent or out
 *  of shape (older backends omit it; the notice is still shown). */
function answerTurn(value: unknown): AnswerNoticeTurn | undefined {
	const candidate = record(value);
	if (
		!candidate ||
		!nonBlankString(candidate.terminalEpoch) ||
		/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(candidate.terminalEpoch) ||
		new TextEncoder().encode(candidate.terminalEpoch).length >
			MAX_ANSWER_TURN_EPOCH_BYTES ||
		!positiveInteger(candidate.turns)
	) {
		return undefined;
	}
	return {
		terminalEpoch: candidate.terminalEpoch,
		turns: candidate.turns,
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
		!isNoticeId(notice.id) ||
		typeof notice.text !== "string" ||
		!isNoticeId(event.subscriber)
	) {
		return undefined;
	}
	const from = sender(notice.sender);
	const place = kept(notice.kept);
	const count = notice.summaryCount;
	const turn = isAnswerNotice({ id: notice.id }) ? answerTurn(notice.turn) : undefined;
	return {
		kind: "notice",
		id: notice.id,
		text: notice.text,
		...(from && !place && count === undefined && validLimit(notice.limit, from)
			? { limit: notice.limit }
			: {}),
		...(place && typeof count === "number" && Number.isSafeInteger(count) && count > 0
			? { summaryCount: count }
			: {}),
		...(turn ? { turn } : {}),
		subscriber: event.subscriber,
		sender: from,
		kept: place,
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
