import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import type { InboxWakeV1 } from "@/lib/interactions/inboxWakeReads";
import { t } from "@/lib/i18n";
import type {
	InboxWakeMessageV1,
	InboxWakeReceiptV1,
} from "@/lib/ipc/inboxWakeReceipt";

/** One inbox message in a conversation: who sent it, and its title in one
 * line above its text. */
export interface InboxMessagePresentation {
	readonly key: string;
	/** Absent when the sender is unknown. */
	readonly sender?: string;
	readonly title: string;
	readonly text: string;
}

export interface InboxWakePresentation {
	/** How many messages the wake stands for. */
	readonly count: number;
	/** The messages the backend named, oldest first; none when it could not. */
	readonly messages: readonly InboxMessagePresentation[];
}

/** How Markdown opens a heading, a quote or a list item. */
const LINE_MARKER = /^(?:#{1,6}|>|[-*+]|\d+[.)])\s+/u;

/** The first line of `text` that says something, without its Markdown. */
function firstLine(text: string): string {
	for (const line of text.split("\n")) {
		const words = line
			.trim()
			.replace(LINE_MARKER, "")
			.replace(/\*\*|`/gu, "");
		if (/[\p{L}\p{N}]/u.test(words)) return words;
	}
	return "";
}

/** Who sent a message: this app's name for the Agent the backend recorded,
 * else the name `dure send` put ahead of the message when it was sent (an
 * Agent since removed, or a message from before senders were recorded), else
 * the label the sender chose. None of them is an authenticated identity. */
function senderName(
	{ agentId, label }: InboxWakeMessageV1,
	header: ReturnType<typeof splitDureSendHeader>,
	agentName: (agentId: string) => string | undefined,
): string | undefined {
	const name =
		(agentId === undefined ? undefined : agentName(agentId)) ??
		header?.agentName;
	if (name) return name;
	if (label !== undefined)
		return t("agents.heldPrompts.labelSender", { label });
	return agentId === undefined
		? undefined
		: t("agents.heldPrompts.unnamedAgent");
}

/** `dure send` titles a message with only its header, so such a message is
 * titled by its own first line. */
function presentInboxMessage(
	message: InboxWakeMessageV1,
	agentName: (agentId: string) => string | undefined,
): InboxMessagePresentation {
	const header = splitDureSendHeader(message.title);
	const sender = senderName(message, header, agentName);
	const title =
		(header ? header.body : message.title).trim() || firstLine(message.text);
	return {
		key: message.interactionId,
		...(sender ? { sender } : {}),
		title: title || t("agents.chat.inbox.message"),
		text: message.text,
	};
}

/** What a wake's row says. A wake for one message is that message's, the
 * first the backend names; a digest counts its backlog as its prompt did. */
export function presentInboxWake(
	wake: InboxWakeV1,
	receipt: InboxWakeReceiptV1 | undefined,
	agentName: (agentId: string) => string | undefined,
): InboxWakePresentation {
	const messages = receipt?.messages ?? [];
	return {
		count: wake.messages,
		messages: (wake.messages === 1 ? messages.slice(0, 1) : messages).map(
			(message) => presentInboxMessage(message, agentName),
		),
	};
}
