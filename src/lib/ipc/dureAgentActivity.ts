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
import {
	parseTurnFailureReason,
	type TurnFailureCause,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import { hasOnlyKeys, asRecord as record } from "@/lib/payloadGuards";

const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const DECIMAL = /^(0|[1-9][0-9]{0,19})$/;
/** A closed value a `wait` may carry: its kind, code or check. */
const WAIT_TOKEN = /^[a-z0-9_]{1,128}$/;
const VERSION = /^[A-Za-z0-9.+-]{1,64}$/;

/** What a prompt that waits on a person waits on (#3475): `kind` is
 * `login` (the session's own login), `resume` or `person`, or a kind this
 * app doesn't know yet; `code` is the runtime's code and `check` the failed
 * check of the account's folder, each only when the backend gave one. */
export interface DureAgentActivityWaitV1 {
	kind: string;
	code?: string;
	check?: string;
}

/** Why a turn failed: Dure's reason, and what the provider reported of it
 * where the backend knows that. Its words never come this way. */
interface DureAgentActivityFailureV1 {
	reason: TurnFailureReason;
	cause?: TurnFailureCause;
}

/** One chat Agent's state as its backend reads it from the committed
 * conversation and the runtime projection. */
export interface DureAgentActivityV1 {
	agentId: string;
	interactionSessionId: string;
	lifecycle: "starting" | "running" | "exited";
	activity: "working" | "waiting";
	attention: "none" | "input_required" | "approval_required" | "error";
	/** The open request a person must answer, or the failed turn. */
	attentionId?: string;
	/** Only a backend that checked the pending permission can say this. */
	needsFiles?: boolean;
	/** When that request began (Unix ms), from a backend that sends the
	 * feed's since form. */
	attentionSinceUnixMs?: number;
	compactingSinceUnixMs?: number;
	timelineEpoch: string;
	/** The newest finished turn's row (decimal); grows exactly when a turn
	 * finishes. */
	turnCompletedSequence: string;
	/** What the prompt that waits on a person waits on, from a backend that
	 * sends the feed's wait form. A record without it waits on nobody. */
	wait?: DureAgentActivityWaitV1;
	/** Why the turn `attentionId` names failed, from a backend that sends the
	 * feed's failure form. */
	turnFailure?: DureAgentActivityFailureV1;
}

export type DureAgentActivityEventV1 =
	/** Every chat Agent's state: on subscribe, after dropped announcements,
	 * and after the subscription reconnected. */
	| { kind: "snapshot"; agents: DureAgentActivityV1[] }
	| { kind: "changes"; changes: DureAgentActivityV1[]; removed: string[] }
	/** The subscription ended; nothing more arrives on it. */
	| { kind: "error"; error: DureBackendRequestError };

export type DureAgentActivitySubscriptionV1 = DureBackendFeedSubscriptionV1;

function domainId(value: unknown): value is string {
	return typeof value === "string" && DOMAIN_ID.test(value);
}

function waitToken(value: unknown): value is string {
	return typeof value === "string" && WAIT_TOKEN.test(value);
}

/** A record's `wait`, read leniently: one this app can't read is dropped,
 * never the record, so a newer backend's wait can't break the feed. */
function parseWait(value: unknown): DureAgentActivityWaitV1 | undefined {
	const wait = record(value);
	if (!wait || !waitToken(wait.kind)) return undefined;
	return {
		kind: wait.kind,
		...(waitToken(wait.code) && { code: wait.code }),
		...(waitToken(wait.check) && { check: wait.check }),
	};
}

/** A record's `turnFailure`, read as leniently: a reason this app has no
 * words for is a failure whose reason nobody knows. */
function parseFailure(value: unknown): DureAgentActivityFailureV1 | undefined {
	const failure = record(value);
	const reason = typeof failure?.reason === "string" ? parseTurnFailureReason(failure.reason) : undefined;
	if (!failure || !reason) return undefined;
	const error = waitToken(failure.error) ? failure.error : null;
	const status = Number.isSafeInteger(failure.status) ? (failure.status as number) : null;
	const version = failure.requiredRuntimeVersion;
	const requiredRuntimeVersion = typeof version === "string" && VERSION.test(version) ? version : null;
	return error === null && status === null && requiredRuntimeVersion === null
		? { reason }
		: { reason, cause: { error, status, words: null, requiredRuntimeVersion } };
}

function contractError() {
	return new DureBackendRequestError(
		"agent_activity_response_invalid",
		t("ipc.agentConversation.invalidResponse"),
		{ kind: "contract" },
	);
}

export function parseDureAgentActivityV1(
	value: unknown,
): DureAgentActivityV1 | undefined {
	const candidate = record(value);
	if (
		!candidate ||
		!hasOnlyKeys(candidate, [
			"agentId",
			"interactionSessionId",
			"lifecycle",
			"activity",
			"attention",
			"attentionId",
			"needsFiles",
			"attentionSinceUnixMs",
			"compactingSinceUnixMs",
			"timelineEpoch",
			"turnCompletedSequence",
			"turnFailure",
			"wait",
		]) ||
		!domainId(candidate.agentId) ||
		!domainId(candidate.interactionSessionId) ||
		!domainId(candidate.timelineEpoch) ||
		(candidate.lifecycle !== "starting" &&
			candidate.lifecycle !== "running" &&
			candidate.lifecycle !== "exited") ||
		(candidate.activity !== "working" && candidate.activity !== "waiting") ||
		(candidate.attention !== "none" &&
			candidate.attention !== "input_required" &&
			candidate.attention !== "approval_required" &&
			candidate.attention !== "error") ||
		!(
			candidate.attentionId === undefined ||
			(typeof candidate.attentionId === "string" &&
				candidate.attentionId.length > 0 &&
				candidate.attentionId.length <= 512)
		) ||
		typeof candidate.turnCompletedSequence !== "string" ||
		!DECIMAL.test(candidate.turnCompletedSequence)
	) {
		return undefined;
	}
	const wait = parseWait(candidate.wait);
	const turnFailure = candidate.attention === "error" ? parseFailure(candidate.turnFailure) : undefined;
	return {
		agentId: candidate.agentId,
		interactionSessionId: candidate.interactionSessionId,
		lifecycle: candidate.lifecycle,
		activity: candidate.activity,
		attention: candidate.attention,
		...(candidate.attentionId === undefined
			? {}
			: { attentionId: candidate.attentionId }),
		...(candidate.attention === "approval_required" && typeof candidate.needsFiles === "boolean" && {
			needsFiles: candidate.needsFiles,
		}),
		...(Number.isSafeInteger(candidate.attentionSinceUnixMs) && {
			attentionSinceUnixMs: candidate.attentionSinceUnixMs as number,
		}),
		...(candidate.lifecycle === "running" && candidate.attention === "none" && Number.isSafeInteger(candidate.compactingSinceUnixMs) && {
			compactingSinceUnixMs: candidate.compactingSinceUnixMs as number,
		}),
		timelineEpoch: candidate.timelineEpoch,
		turnCompletedSequence: candidate.turnCompletedSequence,
		...(wait && { wait }),
		...(turnFailure && { turnFailure }),
	};
}

function parseAgents(value: unknown): DureAgentActivityV1[] | undefined {
	if (!Array.isArray(value)) return undefined;
	const agents = value.map(parseDureAgentActivityV1);
	return agents.every((agent) => agent !== undefined)
		? (agents as DureAgentActivityV1[])
		: undefined;
}

/** The backend subscription that reports what every chat-runtime Agent on it
 * is doing: the chat runtime's Host-like tier. */
const AGENT_ACTIVITY_FEED: DureBackendFeedV1<
	Exclude<DureAgentActivityEventV1, { kind: "error" }>
> = {
	operation: "agent_conversation.activity.subscribe",
	capability: "agent_conversation.activity.v1",
	topic: "agent_conversation.activity",
	subscriptionPrefix: "agent-activity",
	opening: (result) => {
		const agents = parseAgents(result.agents);
		return agents ? [{ kind: "snapshot", agents }] : undefined;
	},
	event: (event) => {
		if (event.agents !== undefined) {
			const agents = parseAgents(event.agents);
			return agents ? { kind: "snapshot", agents } : undefined;
		}
		const changes = parseAgents(event.changes);
		const removed = event.removed;
		return changes && Array.isArray(removed) && removed.every(domainId)
			? { kind: "changes", changes, removed }
			: undefined;
	},
	contractError,
	transportFailure: (cause) =>
		dureBackendInvokeFailure(
			cause,
			"agent_activity_transport_failed",
			t("ipc.agentConversation.requestFailed"),
		),
};

/** Subscribe to the chat runtime tier of one backend profile. The first
 * event is the snapshot the subscription opened with; every later event
 * applies on top of the one before. Resolves to `null` when that backend
 * predates the tier. */
export function subscribeDureAgentActivity(
	profileId: string,
	onEvent: (event: DureAgentActivityEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureAgentActivitySubscriptionV1 | null> {
	return subscribeDureBackendFeed(
		AGENT_ACTIVITY_FEED,
		profileId,
		onEvent,
		options,
	);
}
