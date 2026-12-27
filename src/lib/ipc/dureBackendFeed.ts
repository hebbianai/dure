import { activeBackendSubscription } from "./dureBackendSubscription";
import { Channel, invoke } from "@tauri-apps/api/core";
import {
	type DureBackendIdentity,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
	parseDureBackendEnvelope,
} from "@/lib/ipc/dureBackend";
import { selectedDureBackendRoute } from "@/lib/ipc/dureBackendRoute";
import { asRecord as record } from "@/lib/payloadGuards";

const MAX_QUEUED_EVENTS = 64;

/** A backend subscription about every Agent on one backend profile: one
 * row per feed, read by one subscription lifecycle. */
export interface DureBackendFeedV1<Event> {
	readonly operation: string;
	readonly capability: string;
	readonly topic: string;
	/** Prefix of this window's subscription ids. */
	readonly subscriptionPrefix: string;
	/** The events the subscription's opening result stands for, delivered
	 * before any other; `undefined` when the result is malformed. */
	opening(result: Record<string, unknown>): Event[] | undefined;
	/** One event body of the feed's topic; `undefined` when malformed. */
	event(body: Record<string, unknown>): Event | undefined;
	/** What a response that breaks the feed's contract becomes. */
	contractError(): DureBackendRequestError;
	/** What a subscribe call that failed in transport becomes. */
	transportFailure(cause: unknown): DureBackendRequestError;
}

export type DureBackendFeedEventV1<Event> =
	| Event
	/** The subscription ended; nothing more arrives on it. */
	| { kind: "error"; error: DureBackendRequestError };

export interface DureBackendFeedSubscriptionV1 {
	backend: DureBackendIdentity;
	close(): Promise<void>;
}

interface FeedChannel {
	onmessage: (message: unknown) => void;
}

export interface DureBackendFeedOptionsV1 {
	invokeCommand?: DureBackendInvoke;
	channelFactory?: () => FeedChannel;
	subscriptionId?: () => string;
}

function parseFeedMessage<Event>(
	feed: DureBackendFeedV1<Event>,
	value: unknown,
	expected: { subscriptionId: string; backend: DureBackendIdentity },
): DureBackendFeedEventV1<Event> | undefined {
	const candidate = record(value);
	if (
		candidate?.schemaVersion !== 1 ||
		candidate.subscriptionId !== expected.subscriptionId
	) {
		return undefined;
	}
	if (candidate.kind === "error") {
		const error = record(candidate.error);
		return error &&
			typeof error.code === "string" &&
			typeof error.message === "string"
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
	const event = record(candidate.event);
	if (
		candidate.kind !== "event" ||
		candidate.backendId !== expected.backend.id ||
		event?.schemaVersion !== 1 ||
		event.topic !== feed.topic
	) {
		return undefined;
	}
	return feed.event(event);
}

/** Subscribe to one feed of one backend profile. The opening result's
 * events arrive first; every later event applies on top of the ones before.
 * Resolves to `null` when that backend predates the feed. */
export async function subscribeDureBackendFeed<Event>(
	feed: DureBackendFeedV1<Event>,
	profileId: string,
	onEvent: (event: DureBackendFeedEventV1<Event>) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	const invokeCommand =
		options?.invokeCommand ??
		((command: string, arguments_: Record<string, unknown>) =>
			invoke(command, arguments_));
	const subscriptionId =
		options?.subscriptionId?.() ??
		`${feed.subscriptionPrefix}-${crypto.randomUUID()}`;
	const channel: FeedChannel =
		options?.channelFactory?.() ?? new Channel<unknown>();
	// Events can arrive before the subscribe call returns its opening result;
	// they wait for it so they apply on top of it.
	const queued: unknown[] = [];
	let queueOverflow = false;
	let dispatch: ((message: unknown) => void) | undefined;
	channel.onmessage = (message) => {
		if (dispatch) dispatch(message);
		else if (queued.length < MAX_QUEUED_EVENTS) queued.push(message);
		else queueOverflow = true;
	};
	let raw: unknown;
	try {
		raw = await invokeCommand("dure_backend_subscribe", {
			route: selectedDureBackendRoute(profileId),
			subscriptionId,
			operation: feed.operation,
			body: { schemaVersion: 1 },
			channel,
		});
	} catch (cause) {
		const error = feed.transportFailure(cause);
		if (dureBackendCapabilityMissing(error, feed.capability)) return null;
		throw error;
	}
	const response = parseDureBackendEnvelope(raw);
	const opening = response ? feed.opening(response.result) : undefined;
	if (!response || !opening) {
		void invokeCommand("dure_backend_unsubscribe", { subscriptionId }).catch(
			() => {},
		);
		throw feed.contractError();
	}
	const subscription = activeBackendSubscription(invokeCommand, subscriptionId);
	dispatch = (message) => {
		if (subscription.closed) return;
		onEvent(
			parseFeedMessage(feed, message, {
				subscriptionId,
				backend: response.backend,
			}) ?? { kind: "error", error: feed.contractError() },
		);
	};
	for (const event of opening) onEvent(event);
	for (const message of queued) dispatch(message);
	// Updates were lost before the opening applied: the subscription can no
	// longer be trusted, so it ends and is opened again.
	if (queueOverflow) onEvent({ kind: "error", error: feed.contractError() });
	return { backend: response.backend, close: subscription.close };
}
