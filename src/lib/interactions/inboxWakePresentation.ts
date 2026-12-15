import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import { promptLine } from "@/lib/agents/promptLine";
import type { InboxWakeV1 } from "@/lib/interactions/inboxWakeReads";
import {
	remoteAgentName,
	remoteQuote,
	remoteSenderName,
} from "@/lib/interactions/remoteSender";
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
	/** The message below its title; empty when the title says it all. */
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

/** The first line of `text` that says something, without its Markdown, and
 * the text after it. */
function opening(text: string): { line: string; rest: string } {
	const lines = text.split("\n");
	for (const [index, line] of lines.entries()) {
		const words = line
			.trim()
			.replace(LINE_MARKER, "")
			.replace(/\*\*|`/gu, "");
		if (/[\p{L}\p{N}]/u.test(words)) {
			return {
				line: words,
				rest: lines
					.slice(index + 1)
					.join("\n")
					.trim(),
			};
		}
	}
	return { line: "", rest: text };
}

/** Who sent a message: an agent on another backend, as this computer's link
 * there read it, unquoted since no sender claimed it; else this app's name
 * for the Agent the backend recorded, else the name `dure send` put ahead of
 * the message when it was sent (an Agent since removed, or a message from
 * before senders were recorded), else the label the sender chose. None of
 * them is an authenticated identity. */
function senderName(
	{ agentId, label, remote }: InboxWakeMessageV1,
	header: ReturnType<typeof splitDureSendHeader>,
	agentName: (agentId: string) => string | undefined,
): string | undefined {
	if (remote) return remoteSenderName(remote);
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
 * titled by its own first line. A body that opens with its title shows from
 * the next line, so the title never reads twice. A message from an agent on
 * another backend shows what that agent wrote, titled by its first line,
 * never the frame a backend here wrote around it for the agent, which names
 * the sender, and a relaying computer, by ID. */
function presentInboxMessage(
	message: InboxWakeMessageV1,
	agentName: (agentId: string) => string | undefined,
): InboxMessagePresentation {
	const header = splitDureSendHeader(message.title);
	const sender = senderName(message, header, agentName);
	const shown = message.framed
		? framedShown(message)
		: {
				title: (header ? header.body : message.title).trim(),
				text: message.text,
			};
	const body = opening(shown.text);
	const title = shown.title || body.line;
	return {
		key: message.interactionId,
		...(sender ? { sender } : {}),
		title: title || t("agents.chat.inbox.message"),
		text: body.line && body.line === title ? body.rest : shown.text,
	};
}

/** A message a link framed around another machine's text: what was
 * written, when the message ends with it, as a remote agent's message and a
 * relayed one do. Otherwise a child Run's result, titled by what the child
 * did, in this computer's backend's words, and opening onto the start of
 * its answer. */
function framedShown(message: InboxWakeMessageV1): {
	title: string;
	text: string;
} {
	const quote = remoteQuote(message.text);
	if (quote?.ends) return { title: "", text: quote.text };
	const { remote } = message;
	const child = remote && `Child Run ${remote.agentId} on ${remote.profileId} `;
	// What the child did, in this computer's words; its sender names it.
	const did =
		child && message.title.startsWith(child)
			? message.title.slice(child.length)
			: undefined;
	return {
		title: did
			? `${did.charAt(0).toUpperCase()}${did.slice(1)}`
			: (remote
					? message.title.split(remote.agentId).join(remoteAgentName(remote))
					: message.title
				).trim(),
		text: quote?.text ?? "",
	};
}

/** What another machine wrote, in a message a link framed for an agent: its
 * first line, and the rest; nothing when the message quotes nothing. Never
 * the frame, which names the sender by ID. */
export function framedMessagePreview(markdown: string): {
	title: string;
	text: string;
} {
	const quote = remoteQuote(markdown);
	if (!quote) return { title: "", text: "" };
	const { line, rest } = opening(quote.text);
	return { title: line, text: rest };
}

/** What a wake is called without its messages. */
export function inboxWakeLabel(count: number): string {
	return count === 1
		? t("agents.chat.inbox.message")
		: t("agents.chat.inbox.digest", { n: count });
}

/** What a wake told its agent, as the line a list of agents shows
 * (`promptLine`): its message's title, or the answer to a question the agent
 * asked, whose title is that question. A digest says how many messages it
 * stands for, and a wake whose message the backend can't name only that one
 * arrived. */
export function inboxWakeLine(
	wake: InboxWakeV1,
	receipt?: InboxWakeReceiptV1,
): string {
	const message = wake.messages === 1 ? receipt?.messages[0] : undefined;
	const told =
		message?.kind === "answer"
			? message.text
			: message && presentInboxMessage(message, () => undefined).title;
	return (told && promptLine(told)) || inboxWakeLabel(wake.messages);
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
