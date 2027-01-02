import { activeBackendSubscription } from "./dureBackendSubscription";
import { Channel, invoke } from "@tauri-apps/api/core";
import {
	type AgentContinueTurnRequestV1,
	type AgentGoalPutRequestV1,
	type AgentGoalRecordV1,
	type AgentInputObservationV1,
	type AgentInputReadRequestV1,
	type AgentInteractionBindingV1,
	type AgentProviderRuntimeFenceV1,
	type AgentQueuedInputPageV1,
	type AgentQueuedTurnRecordV1,
	type AgentQueueReadRequestV1,
	type AgentStartTurnIntentV1,
	type AgentTimelineCursorV1,
	type AgentTimelineReadRequestV1,
	type AgentTimelineReadV1,
	parseAgentGoalRecordV1,
	parseAgentInteractionBindingV1,
	parseAgentQueuedInputPageV1,
	parseAgentQueuedTurnRecordV1,
	parseAgentRuntimeFenceV1,
	parseAgentStartTurnIntentV1,
	parseAgentTimelineCursorV1,
	parseAgentTimelineReadV1,
	sameAgentRuntimeFence,
} from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import type { ProviderConversationActivity } from "@/lib/ipc/conversations";
import {
	createDureBackendRequester,
	DureBackendAuthorityFence,
	type DureBackendIdentity,
	type DureBackendInputOriginV1,
	type DureBackendInvoke,
	DureBackendRequestError,
	type DureBackendOperation,
	dureBackendCapabilityMissing,
	dureBackendInvokeFailure,
	parseDureBackendEnvelope,
} from "@/lib/ipc/dureBackend";
import {
	type DureBackendRouteAuthorityV1,
	selectedDureBackendRoute,
} from "@/lib/ipc/dureBackendRoute";
import {
	hasOnlyKeys,
	nonNegativeInteger,
	asRecord as record,
} from "@/lib/payloadGuards";

const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,511}$/;
const MAX_QUEUED_EVENTS = 64;
const READ_PROVIDER_HISTORY_OPERATION =
	"agent_conversation.read_provider_history";
/** A backend that reads the history between two transcript offsets, as a
 * gap in a Chat timeline asks for. */
const READ_PROVIDER_HISTORY_AFTER_CAPABILITY =
	"agent_conversation.read_provider_history.after.v1";

/** The backend decides where one input goes (`deliver_input`). */
export const DELIVER_INPUT_CAPABILITY = "agent_conversation.deliver_input.v1";
/** Where it went: words other than `refused`, which the client throws. */
const DELIVERIES = [
	"started",
	"steered",
	"queued",
	"relaunching",
	"withdrawn",
	"unconfirmed",
] as const;
export type AgentInputDeliveryV1 = (typeof DELIVERIES)[number];

type AgentConversationReadRequestV1 = AgentTimelineReadRequestV1;

/** Counts by message ID. What is no count says nothing. */
function omittedCounts(value: unknown): Record<string, number> | undefined {
	const counts = Object.entries(record(value) ?? {}).filter(
		(entry): entry is [string, number] => Number.isSafeInteger(entry[1]) && Number(entry[1]) > 0,
	);
	return counts.length ? Object.fromEntries(counts) : undefined;
}

function readEnvelope(
	result: Record<string, unknown>,
	request: AgentTimelineReadRequestV1,
) {
	const read = parseAgentTimelineReadV1(result.read, request);
	if (read?.type === "page") {
		if (record(result.place)?.kind === "cloud") read.page.place = { kind: "cloud" };
		// Backends through 0.3.78 say the place but not `stops`. The Claude
		// clause goes once none of them is supported.
		if (
			result.stops === false ||
			(read.page.place && read.page.binding.providerId === "claude")
		)
			read.page.stops = false;
		const omitted = omittedCounts(result.privateDetailsOmitted);
		if (omitted) read.page.privateDetailsOmitted = omitted;
		const login = record(result.failedOn);
		const credentialId = login?.credentialReferenceId;
		if (
			read.page.latestFailure &&
			typeof login?.providerId === "string" &&
			(credentialId === null || typeof credentialId === "string")
		)
			read.page.latestFailure = {
				...read.page.latestFailure,
				login: {
					provider: login.providerId,
					...(credentialId !== null && { credentialId }),
				},
			};
	}
	return read;
}

export type AgentConversationStartTurnV1 = AgentStartTurnIntentV1;
type TurnEffectState = "prepared" | "accepted" | "failed" | "uncertain";

interface AgentConversationCancelQueuedTurnV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	clientMessageId: string;
	/** For Dure's notice: the revision the person saw. */
	noticeRevision?: string;
}

export interface AgentConversationAnswerPendingV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	runtime: AgentProviderRuntimeFenceV1;
	requestId: string;
	clientMessageId: string;
	idempotencyKey: string;
	answer: unknown;
	requestedAtMs: number;
}

/** One older page of the provider history a Chat session's timeline was
 * seeded from, ending `before` a transcript cursor: where the seeded history
 * starts, or an earlier page's `olderCursor`. */
interface AgentProviderHistoryReadRequestV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	/** The conversation being paged; a session that moved to another one
	 * refuses the read. */
	providerConversationRef: string;
	before: number;
	/** Where the page may start at the earliest: where the rows above a gap
	 * end. Absent at the transcript's start. */
	after?: number;
}

export interface AgentConversationInterruptTurnV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	runtime: AgentProviderRuntimeFenceV1;
	turnId: string;
	clientMessageId: string;
	interruptRequestId: string;
	requestedAtMs: number;
}

export type AgentConversationInvalidationV1 =
	| {
			kind: "changed";
			interactionSessionId: string;
			timelineCursor: AgentTimelineCursorV1;
			kinds: Array<
				| "timeline"
				| "live_text"
				| "pending_requests"
				| "history_gap"
				| "runtime"
				| "goal"
				| "recovery"
			>;
	  }
	| {
			kind: "reset_required";
			interactionSessionId: string;
			backendReplaced?: boolean;
	  }
	| { kind: "error"; error: DureBackendRequestError };

export interface AgentConversationSubscriptionV1 {
	subscriptionId: string;
	backend: DureBackendIdentity;
	routeAuthority: DureBackendRouteAuthorityV1;
	initial: AgentTimelineReadV1;
	close(): Promise<void>;
}

export interface DureAgentConversationClient {
	inspectInput(
		request: AgentInputReadRequestV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentInputObservationV1 | null>;

	readQueue(
		request: AgentQueueReadRequestV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentQueuedInputPageV1>;
	/** The page of the session's provider history that ends `before` a
	 * transcript cursor and starts no earlier than `after`: older than its
	 * seeded timeline, or in a gap between its rows. The backend that owns
	 * the session reads it, on the session's exact route, from the
	 * conversation the binding names, so a remote project's history is read
	 * where its transcript is. Null when there is no conversation yet or that
	 * backend predates the read. */
	readProviderHistory(
		binding: AgentInteractionBindingV1,
		range: { before: number; after: number },
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<ProviderConversationActivity | null>;
	/** `inputOrigin`, here and for a new or steered turn, marks the
	 * person's own message. */
	enqueueTurn(
		request: AgentConversationStartTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
		inputOrigin?: DureBackendInputOriginV1,
	): Promise<AgentQueuedTurnRecordV1>;
	cancelQueuedTurn(
		request: AgentConversationCancelQueuedTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentQueuedTurnRecordV1>;
	putGoal(
		request: AgentGoalPutRequestV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentGoalRecordV1>;
	inspect(agentId: string): Promise<{
		backend: DureBackendIdentity;
		routeAuthority: DureBackendRouteAuthorityV1;
		binding: AgentInteractionBindingV1 | null;
	}>;
	recover(
		expectedBinding: AgentInteractionBindingV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentInteractionBindingV1>;
	read(request: AgentConversationReadRequestV1): Promise<{
		backend: DureBackendIdentity;
		routeAuthority: DureBackendRouteAuthorityV1;
		read: AgentTimelineReadV1;
	}>;
	subscribe(
		request: AgentConversationReadRequestV1,
		onInvalidation: (event: AgentConversationInvalidationV1) => void,
	): Promise<AgentConversationSubscriptionV1>;
	startTurn(
		request: AgentConversationStartTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
		inputOrigin?: DureBackendInputOriginV1,
	): Promise<TurnEffectState>;
	continueTurn(
		request: AgentContinueTurnRequestV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<TurnEffectState | null>;
	/** One input, which the backend takes into the running turn, a new
	 * turn or the conversation's queue. Asked again with its IDs, it is
	 * looked up, not delivered twice. A turn its provider refused throws. */
	deliverInput(
		request: AgentConversationStartTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
		inputOrigin?: DureBackendInputOriginV1,
	): Promise<AgentInputDeliveryV1>;
	/** Resolves only after confirmed delivery into the running turn.
	 * A rejected request may already have reached the provider. Only for a
	 * backend without `deliver_input`. It goes in 0.4.0. */
	steerTurn(
		request: AgentConversationStartTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
		inputOrigin?: DureBackendInputOriginV1,
	): Promise<void>;
	answerPending(
		request: AgentConversationAnswerPendingV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<void>;
	interruptTurn(
		request: AgentConversationInterruptTurnV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<void>;
}

/** The ID under which `deliver_input` queues input whose turn did not take
 * it, such as a refused steer. */
export const requeuedInputId = (clientMessageId: string) =>
	`${clientMessageId}-queued`;

interface ConversationChannel {
	onmessage: (message: unknown) => void;
}

type ConversationChannelFactory = () => ConversationChannel;

function domainId(value: unknown): value is string {
	return typeof value === "string" && DOMAIN_ID.test(value);
}

function token(value: unknown): value is string {
	return typeof value === "string" && TOKEN.test(value);
}

function contractError(code = "agent_conversation_response_invalid") {
	return new DureBackendRequestError(
		code,
		t("ipc.agentConversation.invalidResponse"),
		{ kind: "contract" },
	);
}

/** A provider history page as the shared transcript reader answers it: the
 * conversation that was asked for, whole messages, and a cursor that moves
 * back. Tool calls are checked one by one where they are shown. */
function parseProviderHistoryPage(
	value: unknown,
	request: AgentProviderHistoryReadRequestV1,
): ProviderConversationActivity | null {
	const activity = record(value);
	if (
		activity?.schemaVersion !== 1 ||
		!domainId(activity.provider) ||
		activity.conversationId !== request.providerConversationRef ||
		typeof activity.historyComplete !== "boolean" ||
		!(
			activity.finalResponse === null ||
			typeof activity.finalResponse === "string"
		) ||
		!Array.isArray(activity.entries) ||
		!activity.entries.every((entry) => {
			const candidate = record(entry);
			return (
				candidate !== undefined &&
				(candidate.role === "user" || candidate.role === "agent") &&
				typeof candidate.text === "string"
			);
		}) ||
		!(activity.tools === undefined || Array.isArray(activity.tools)) ||
		!(
			activity.olderCursor === undefined ||
			(nonNegativeInteger(activity.olderCursor) &&
				activity.olderCursor < request.before &&
				activity.olderCursor > (request.after ?? -1))
		)
	) {
		return null;
	}
	return activity as unknown as ProviderConversationActivity;
}

function parseSubscriptionEvent(
	value: unknown,
	expected: {
		subscriptionId: string;
		backend: DureBackendIdentity;
		interactionSessionId: string;
		timelineEpoch: string;
	},
): AgentConversationInvalidationV1 | undefined {
	const candidate = record(value);
	if (
		candidate?.schemaVersion !== 1 ||
		candidate.subscriptionId !== expected.subscriptionId
	) {
		return undefined;
	}
	if (candidate.kind === "error") {
		const error = record(candidate.error);
		return hasOnlyKeys(candidate, [
			"schemaVersion",
			"kind",
			"subscriptionId",
			"error",
		]) &&
			error &&
			hasOnlyKeys(error, ["code", "message", "details"]) &&
			token(error.code) &&
			typeof error.message === "string" &&
			error.message.length <= 512
			? {
					kind: "error",
					error: new DureBackendRequestError(
						error.code,
						error.message,
						{ kind: "transport" },
						record(error.details),
					),
				}
			: undefined;
	}
	if (
		candidate.kind !== "event" ||
		!hasOnlyKeys(candidate, [
			"schemaVersion",
			"kind",
			"subscriptionId",
			"backendId",
			"backendGeneration",
			"event",
		]) ||
		candidate.backendId !== expected.backend.id ||
		!token(candidate.backendGeneration)
	) {
		return undefined;
	}
	const event = record(candidate.event);
	if (
		event?.schemaVersion !== 1 ||
		typeof event.topic !== "string" ||
		!token(event.subscriptionRequestId)
	) {
		return undefined;
	}
	if (event.topic === "agent_conversation.reset_required") {
		return hasOnlyKeys(event, [
			"schemaVersion",
			"topic",
			"subscriptionRequestId",
			"interactionSessionId",
		]) &&
			domainId(event.interactionSessionId) &&
			event.interactionSessionId === expected.interactionSessionId
			? {
					kind: "reset_required",
					interactionSessionId: event.interactionSessionId,
					backendReplaced:
						candidate.backendGeneration !== expected.backend.generation,
				}
			: undefined;
	}
	if (event.topic !== "agent_conversation.changed") return undefined;
	if (candidate.backendGeneration !== expected.backend.generation) {
		return undefined;
	}
	if (
		!hasOnlyKeys(event, [
			"schemaVersion",
			"topic",
			"subscriptionRequestId",
			"notification",
		])
	) {
		return undefined;
	}
	const notification = record(event.notification);
	const timelineCursor = parseAgentTimelineCursorV1(
		notification?.timelineCursor,
	);
	const kinds = notification?.kinds;
	if (
		!notification ||
		!hasOnlyKeys(notification, [
			"interactionSessionId",
			"timelineCursor",
			"kinds",
		]) ||
		notification.interactionSessionId !== expected.interactionSessionId ||
		!timelineCursor ||
		timelineCursor.epoch !== expected.timelineEpoch ||
		!Array.isArray(kinds) ||
		kinds.length > 6 ||
		new Set(kinds).size !== kinds.length ||
		kinds.some(
			(kind) =>
				![
					"timeline",
					"live_text",
					"pending_requests",
					"history_gap",
					"runtime",
					"goal",
					"recovery",
				].includes(String(kind)),
		)
	) {
		return undefined;
	}
	return {
		kind: "changed",
		interactionSessionId: notification.interactionSessionId,
		timelineCursor,
		kinds: kinds as Array<
			| "timeline"
			| "live_text"
			| "pending_requests"
			| "history_gap"
			| "runtime"
			| "goal"
			| "recovery"
		>,
	};
}

function assertMutationReceipt(
	value: unknown,
	expected: {
		interactionSessionId: string;
		runtime: AgentProviderRuntimeFenceV1;
		clientMessageId: string;
	},
): Record<string, unknown> {
	const receipt = record(value);
	const intent = record(receipt?.intent ?? receipt?.request);
	const runtime = parseAgentRuntimeFenceV1(intent?.runtime);
	if (
		!receipt ||
		!intent ||
		intent.interactionSessionId !== expected.interactionSessionId ||
		intent.clientMessageId !== expected.clientMessageId ||
		!sameAgentRuntimeFence(runtime, expected.runtime)
	) {
		throw contractError("agent_conversation_receipt_invalid");
	}
	return receipt;
}

function assertTurnReceipt(
	value: unknown,
	turn: AgentStartTurnIntentV1,
): Record<string, unknown> & { state: TurnEffectState } {
	const receipt = assertMutationReceipt(value, turn);
	const intent = record(receipt.intent);
	if (
		intent?.turnId !== turn.turnId ||
		intent.input !== turn.input ||
		!["prepared", "accepted", "failed", "uncertain"].includes(
			String(receipt.state),
		)
	)
		throw contractError("agent_conversation_receipt_invalid");
	return receipt as Record<string, unknown> & { state: TurnEffectState };
}

function failedCommandReceipt(receipt: Record<string, unknown>) {
	const diagnostic = record(receipt.providerReceipt);
	const providerCode =
		typeof diagnostic?.errorCode === "string" && diagnostic.errorCode
			? diagnostic.errorCode
			: undefined;
	const detail =
		typeof diagnostic?.errorDetail === "string" && diagnostic.errorDetail
			? diagnostic.errorDetail
			: undefined;
	const prefix = providerCode?.startsWith("cloud_") ? undefined : providerCode;
	const message = prefix && detail
		? `${prefix}: ${detail}`
		: (detail ?? prefix ?? t("agents.chat.error.providerFailed"));
	const clientMessageId = record(receipt.intent)?.clientMessageId;
	return new DureBackendRequestError(
		"agent_conversation_provider_failed",
		message,
		{ kind: "operation", disposition: "terminal" },
		{ state: "failed", ...(providerCode ? { providerCode, clientMessageId } : {}) },
	);
}

function defaultChannelFactory(): ConversationChannel {
	return new Channel<unknown>();
}

export function createDureAgentConversationClient(options?: {
	profileId?: string;
	routeAuthority?: DureBackendRouteAuthorityV1;
	invokeCommand?: DureBackendInvoke;
	channelFactory?: ConversationChannelFactory;
	authority?: DureBackendAuthorityFence;
	subscriptionId?: () => string;
}): DureAgentConversationClient {
	const profileId = options?.profileId ?? "local";
	const invokeCommand =
		options?.invokeCommand ??
		((command: string, arguments_: Record<string, unknown>) =>
			invoke(command, arguments_));
	const channelFactory = options?.channelFactory ?? defaultChannelFactory;
	const authority = options?.authority ?? new DureBackendAuthorityFence();
	const backendRequest = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_conversation_response_invalid",
		invalidResponseMessage: t("ipc.agentConversation.invalidResponse"),
		backendChangedCode: "agent_conversation_backend_changed",
		backendChangedMessage: t("ipc.dureBackend.generationChanged"),
		requestFailedCode: "agent_conversation_transport_failed",
		requestFailedMessage: t("ipc.agentConversation.requestFailed"),
		authority,
	});
	const newSubscriptionId =
		options?.subscriptionId ??
		(() => `chat-subscription-${crypto.randomUUID()}`);

	const requestEffect = async (
		operation: DureBackendOperation,
		body: Record<string, unknown>,
		routeAuthority: DureBackendRouteAuthorityV1,
		inputOrigin?: DureBackendInputOriginV1,
	) =>
		backendRequest(
			operation,
			body,
			{ kind: "exact", authority: routeAuthority },
			inputOrigin,
		);

	return {
		async inspectInput(request, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.inspect_input",
				{ ...request },
				routeAuthority,
			);
			if (response.result.input === null) return null;
			const observation = record(response.result.input);
			if (!observation || !hasOnlyKeys(observation, ["kind", "receipt"]))
				throw contractError();
			const receipt = record(observation.receipt);
			const intent = parseAgentStartTurnIntentV1(receipt?.intent);
			if (
				!intent ||
				intent.interactionSessionId !== request.interactionSessionId ||
				intent.clientMessageId !== request.clientMessageId
			)
				throw contractError();
			if (observation.kind === "queued") {
				const queued = parseAgentQueuedTurnRecordV1(receipt);
				if (!queued) throw contractError();
				return { kind: "queued", intent, state: queued.state };
			}
			if (
				observation.kind !== "turn" ||
				!receipt ||
				!hasOnlyKeys(receipt, [
					"intent",
					"state",
					"providerReceipt",
					"timelineCursor",
					"newlyPrepared",
					"updatedAtMs",
				]) ||
				receipt.newlyPrepared !== false ||
				!nonNegativeInteger(receipt.updatedAtMs) ||
				!parseAgentTimelineCursorV1(receipt.timelineCursor) ||
				!["prepared", "accepted", "failed", "uncertain"].includes(
					String(receipt.state),
				)
			)
				throw contractError();
			return {
				kind: "turn",
				intent,
				state: receipt.state as
					| "prepared"
					| "accepted"
					| "failed"
					| "uncertain",
			};
		},
		async readProviderHistory(binding, { before, after }, routeAuthority) {
			const providerConversationRef = binding.providerConversationRef;
			if (!providerConversationRef) return null;
			const request: AgentProviderHistoryReadRequestV1 = {
				schemaVersion: 1,
				interactionSessionId: binding.interactionSessionId,
				providerConversationRef,
				before,
				// The transcript's start needs no floor, so an older backend
				// still answers it.
				...(after > 0 ? { after } : {}),
			};
			let response: Awaited<ReturnType<typeof requestEffect>>;
			try {
				response = await requestEffect(
					READ_PROVIDER_HISTORY_OPERATION,
					{ ...request },
					routeAuthority,
				);
			} catch (error) {
				if (
					dureBackendCapabilityMissing(
						error,
						READ_PROVIDER_HISTORY_OPERATION,
					) ||
					dureBackendCapabilityMissing(
						error,
						READ_PROVIDER_HISTORY_AFTER_CAPABILITY,
					)
				)
					return null;
				throw error;
			}
			const activity = parseProviderHistoryPage(
				response.result.activity,
				request,
			);
			if (!activity) throw contractError();
			return activity;
		},
		async readQueue(request, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.read_queue",
				{ ...request },
				routeAuthority,
			);
			const page = parseAgentQueuedInputPageV1(
				response.result.page,
				request.interactionSessionId,
				request.afterSequence,
			);
			if (!page) throw contractError();
			return page;
		},
		async enqueueTurn(turn, routeAuthority, inputOrigin) {
			const response = await requestEffect(
				"agent_conversation.enqueue_turn",
				{ ...turn },
				routeAuthority,
				inputOrigin,
			);
			const receipt = parseAgentQueuedTurnRecordV1(response.result.receipt);
			if (
				!receipt ||
				receipt.intent.interactionSessionId !== turn.interactionSessionId ||
				receipt.intent.clientMessageId !== turn.clientMessageId ||
				!sameAgentRuntimeFence(receipt.intent.runtime, turn.runtime) ||
				receipt.intent.turnId !== turn.turnId ||
				receipt.intent.input !== turn.input ||
				receipt.intent.requestedAtMs !== turn.requestedAtMs
			) {
				throw contractError("agent_conversation_receipt_invalid");
			}
			return receipt;
		},
		async cancelQueuedTurn(request, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.cancel_queued_turn",
				{ ...request },
				routeAuthority,
			);
			const receipt = parseAgentQueuedTurnRecordV1(response.result.receipt);
			if (
				receipt?.state !== "canceled" ||
				receipt.intent.interactionSessionId !== request.interactionSessionId ||
				receipt.intent.clientMessageId !== request.clientMessageId
			) {
				throw contractError("agent_conversation_receipt_invalid");
			}
			return receipt;
		},
		async putGoal(request, routeAuthority) {
			const response = await requestEffect(
				"agent_goal.put",
				{ ...request },
				routeAuthority,
			);
			const goal = parseAgentGoalRecordV1(response.result.goal);
			if (
				!goal ||
				goal.agentId !== request.agentId ||
				goal.revision !== request.expectedRevision + 1 ||
				goal.objective !== request.objective ||
				goal.status !== request.status
			)
				throw contractError();
			return goal;
		},
		async inspect(agentId) {
			if (!domainId(agentId))
				throw contractError("agent_conversation_request_invalid");
			const response = await backendRequest(
				"agent_conversation.inspect",
				{
					schemaVersion: 1,
					agentId,
				},
				options?.routeAuthority
					? { kind: "exact", authority: options.routeAuthority }
					: { kind: "complete_selected_snapshot" },
			);
			const binding =
				response.result.binding === null
					? null
					: parseAgentInteractionBindingV1(response.result.binding);
			if (binding === undefined || (binding && binding.agentId !== agentId)) {
				throw contractError();
			}
			return {
				backend: response.backend,
				routeAuthority: response.routeAuthority,
				binding,
			};
		},

		async recover(expectedBinding, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.recover",
				{
					schemaVersion: 1,
					expectedBinding,
				},
				routeAuthority,
			);
			const recovered = parseAgentInteractionBindingV1(response.result.binding);
			if (
				!recovered ||
				recovered.agentId !== expectedBinding.agentId ||
				recovered.interactionSessionId !== expectedBinding.interactionSessionId
			) {
				throw contractError("agent_conversation_recover_receipt_invalid");
			}
			return recovered;
		},

		async read(readRequest) {
			const response = await backendRequest(
				"agent_conversation.read",
				readRequest as unknown as Record<string, unknown>,
				options?.routeAuthority
					? { kind: "exact", authority: options.routeAuthority }
					: { kind: "complete_selected_snapshot" },
			);
			const read = readEnvelope(response.result, readRequest);
			if (
				!read ||
				(read.type === "page"
					? read.page.binding.interactionSessionId
					: read.binding.interactionSessionId) !==
					readRequest.interactionSessionId
			) {
				throw contractError();
			}
			return {
				backend: response.backend,
				routeAuthority: response.routeAuthority,
				read,
			};
		},

		async subscribe(readRequest, onInvalidation) {
			const subscriptionId = newSubscriptionId();
			if (!domainId(subscriptionId)) {
				throw contractError("agent_conversation_subscription_id_invalid");
			}
			const channel = channelFactory();
			const queued: unknown[] = [];
			let queueOverflow = false;
			let dispatch: ((message: unknown) => void) | undefined;
			channel.onmessage = (message) => {
				if (dispatch) {
					dispatch(message);
				} else if (queued.length < MAX_QUEUED_EVENTS) {
					queued.push(message);
				} else {
					queueOverflow = true;
				}
			};
			let raw: unknown;
			try {
				raw = await invokeCommand("dure_backend_subscribe", {
					route: options?.routeAuthority
						? { kind: "exact", authority: options.routeAuthority }
						: selectedDureBackendRoute(profileId),
					subscriptionId,
					body: readRequest,
					channel,
				});
			} catch (error) {
				throw dureBackendInvokeFailure(
					error,
					"agent_conversation_transport_failed",
					t("ipc.agentConversation.requestFailed"),
				);
			}
			const response = parseDureBackendEnvelope(raw);
			const initial = response
				? readEnvelope(response.result, readRequest)
				: undefined;
			const initialInteractionId =
				initial?.type === "page"
					? initial.page.binding.interactionSessionId
					: initial?.binding.interactionSessionId;
			if (
				!response ||
				!initial ||
				initialInteractionId !== readRequest.interactionSessionId
			) {
				void invokeCommand("dure_backend_unsubscribe", {
					subscriptionId,
				}).catch(() => {});
				throw contractError();
			}
			const subscription = activeBackendSubscription(invokeCommand, subscriptionId);
			dispatch = (message) => {
				if (subscription.closed) return;
				const event = parseSubscriptionEvent(message, {
					subscriptionId,
					backend: response.backend,
					interactionSessionId: readRequest.interactionSessionId,
					timelineEpoch:
						initial.type === "page"
							? initial.page.binding.timelineEpoch
							: initial.binding.timelineEpoch,
				});
				onInvalidation(event ?? { kind: "error", error: contractError() });
			};
			for (const message of queued) dispatch(message);
			if (queueOverflow) {
				onInvalidation({
					kind: "reset_required",
					interactionSessionId: readRequest.interactionSessionId,
				});
			}
			return {
				subscriptionId,
				backend: response.backend,
				routeAuthority: response.routeAuthority,
				initial,
				close: subscription.close,
			};
		},

		async startTurn(turn, routeAuthority, inputOrigin) {
			const response = await requestEffect(
				"agent_conversation.start_turn",
				turn as unknown as Record<string, unknown>,
				routeAuthority,
				inputOrigin,
			);
			const receipt = assertTurnReceipt(response.result.receipt, turn);
			return receipt.state;
		},

		async continueTurn(request, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.continue_turn",
				{ ...request },
				routeAuthority,
			);
			if (response.result.receipt === null) return null;
			return assertTurnReceipt(response.result.receipt, request.intent).state;
		},

		async deliverInput({ runtime: _, ...input }, routeAuthority, inputOrigin) {
			const response = await requestEffect(
				"agent_conversation.deliver_input",
				input,
				routeAuthority,
				inputOrigin,
			);
			const { delivery } = response.result;
			const receipt = record(record(response.result.input)?.receipt);
			const kept = record(receipt?.intent);
			// Kept under its own ID, or under a second one after a refused steer.
			const ids = [input.clientMessageId, requeuedInputId(input.clientMessageId)];
			if (
				!receipt ||
				kept?.interactionSessionId !== input.interactionSessionId ||
				!ids.includes(String(kept.clientMessageId)) ||
				kept.input !== input.input
			)
				throw contractError("agent_conversation_receipt_invalid");
			if (delivery === "refused") throw failedCommandReceipt(receipt);
			const known = DELIVERIES.find((word) => word === delivery);
			if (!known) throw contractError("agent_conversation_receipt_invalid");
			return known;
		},

		async steerTurn(turn, routeAuthority, inputOrigin) {
			const response = await requestEffect(
				"agent_conversation.steer_turn",
				turn as unknown as Record<string, unknown>,
				routeAuthority,
				inputOrigin,
			);
			const receipt = assertTurnReceipt(response.result.receipt, turn);
			if (receipt.state === "failed") {
				throw failedCommandReceipt(receipt);
			}
			if (receipt.state !== "accepted") {
				throw new DureBackendRequestError(
					"agent_conversation_steer_unconfirmed",
					t("ipc.agentConversation.deliveryUnconfirmed"),
					{ kind: "operation", disposition: "terminal" },
					{ state: receipt.state },
				);
			}
		},

		async answerPending(answer, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.answer_pending",
				answer as unknown as Record<string, unknown>,
				routeAuthority,
			);
			const receipt = assertMutationReceipt(response.result.receipt, answer);
			const intent = record(receipt.intent);
			const pending = record(receipt.request);
			const pendingRequest = record(pending?.request);
			if (
				intent?.requestId !== answer.requestId ||
				intent.idempotencyKey !== answer.idempotencyKey ||
				pendingRequest?.requestId !== answer.requestId ||
				!["prepared", "succeeded", "failed", "uncertain"].includes(
					String(receipt.state),
				)
			) {
				throw contractError("agent_conversation_receipt_invalid");
			}
			if (receipt.state === "failed") {
				throw failedCommandReceipt(receipt);
			}
			if (receipt.state !== "succeeded") {
				throw new DureBackendRequestError(
					"agent_conversation_answer_unconfirmed",
					t("ipc.agentConversation.deliveryUnconfirmed"),
					{ kind: "operation", disposition: "terminal" },
					{ state: receipt.state },
				);
			}
		},

		async interruptTurn(interrupt, routeAuthority) {
			const response = await requestEffect(
				"agent_conversation.interrupt_turn",
				interrupt as unknown as Record<string, unknown>,
				routeAuthority,
			);
			const receipt = assertMutationReceipt(response.result.receipt, interrupt);
			const requestReceipt = record(receipt.request);
			if (
				requestReceipt?.turnId !== interrupt.turnId ||
				requestReceipt.interruptRequestId !== interrupt.interruptRequestId ||
				!nonNegativeInteger(receipt.completedAtMs)
			) {
				throw contractError("agent_conversation_receipt_invalid");
			}
		},
	};
}
