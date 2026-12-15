import {
	asRecord,
	nonEmptyString,
	nonNegativeInteger,
} from "@/lib/payloadGuards";

/** An agent on another backend, as this computer's link there read it
 * (#1799): this computer's profile of that backend, and the agent's ID and
 * Run name there. Text from another machine, to show, never to look up
 * here. */
export interface InboxWakeRemoteSenderV1 {
	readonly profileId: string;
	readonly agentId: string;
	readonly name?: string;
}

/** One message an agent's inbox wake told it about, or the answer to a
 * question the agent asked. */
export interface InboxWakeMessageV1 {
	interactionId: string;
	kind: "message" | "answer";
	/** The sender as the backend recorded it: its Agent, the label it chose,
	 * both, or neither when the sender is unknown; or an agent on another
	 * backend, beside the label an older app shows. */
	agentId?: string;
	label?: string;
	remote?: InboxWakeRemoteSenderV1;
	/** A link framed it around another machine's text, which the quote that
	 * ends it holds: a remote agent's message, a relayed one, or a child
	 * Run's result. */
	framed?: true;
	/** The message's title, or the question's. */
	title: string;
	/** The message, or the answer. */
	text: string;
	recordedAtMs: number;
}

/** `interaction.wake.inspect`'s answer: the message the wake names first,
 * then the others its digest was written for, oldest first. */
export interface InboxWakeReceiptV1 {
	messages: readonly InboxWakeMessageV1[];
	/** Every message the backend found, those left out for size included. */
	total: number;
}

/** At most this many characters of any part, as the backend bounds them. */
const MOST_REMOTE_CHARACTERS = 160;

const bounded = (value: unknown): value is string =>
	nonEmptyString(value) && value.length <= MOST_REMOTE_CHARACTERS;

/** The remote sender, or undefined when it isn't one this app can read: the
 * message then shows by its label. */
function remoteSender(value: unknown): InboxWakeRemoteSenderV1 | undefined {
	const remote = asRecord(value);
	if (
		!remote ||
		!bounded(remote.profileId) ||
		!bounded(remote.agentId) ||
		(remote.name !== undefined && !bounded(remote.name))
	) {
		return undefined;
	}
	return {
		profileId: remote.profileId,
		agentId: remote.agentId,
		...(remote.name === undefined ? {} : { name: remote.name as string }),
	};
}

function inboxWakeMessage(value: unknown): InboxWakeMessageV1 | undefined {
	const message = asRecord(value);
	if (
		!message ||
		!nonEmptyString(message.interactionId) ||
		(message.kind !== "message" && message.kind !== "answer") ||
		(message.agentId !== undefined && !nonEmptyString(message.agentId)) ||
		(message.label !== undefined && !nonEmptyString(message.label)) ||
		typeof message.title !== "string" ||
		typeof message.text !== "string" ||
		!nonNegativeInteger(message.recordedAtMs)
	) {
		return undefined;
	}
	const remote = remoteSender(message.remote);
	return {
		interactionId: message.interactionId,
		kind: message.kind,
		...(message.agentId === undefined ? {} : { agentId: message.agentId }),
		...(message.label === undefined ? {} : { label: message.label }),
		...(remote ? { remote } : {}),
		...(message.framed === true ? { framed: true as const } : {}),
		title: message.title,
		text: message.text,
		recordedAtMs: message.recordedAtMs,
	};
}

/** The receipt for the wake that names `reference`; undefined when it is
 * malformed or answers another wake. */
export function inboxWakeReceipt(
	value: unknown,
	reference: string,
): InboxWakeReceiptV1 | undefined {
	const receipt = asRecord(value);
	if (
		receipt?.schemaVersion !== 1 ||
		receipt.reference !== reference ||
		!nonNegativeInteger(receipt.total) ||
		!Array.isArray(receipt.messages) ||
		receipt.messages.length > receipt.total
	) {
		return undefined;
	}
	const messages = receipt.messages.flatMap((entry) => {
		const message = inboxWakeMessage(entry);
		return message ? [message] : [];
	});
	return messages.length === receipt.messages.length
		? { messages, total: receipt.total }
		: undefined;
}
