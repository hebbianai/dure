import {
	asRecord,
	nonEmptyString,
	nonNegativeInteger,
} from "@/lib/payloadGuards";

/** One message an agent's inbox wake told it about, or the answer to a
 * question the agent asked. */
export interface InboxWakeMessageV1 {
	interactionId: string;
	kind: "message" | "answer";
	/** The sender as the backend recorded it: its Agent, the label it chose,
	 * both, or neither when the sender is unknown. */
	agentId?: string;
	label?: string;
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
	return {
		interactionId: message.interactionId,
		kind: message.kind,
		...(message.agentId === undefined ? {} : { agentId: message.agentId }),
		...(message.label === undefined ? {} : { label: message.label }),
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
