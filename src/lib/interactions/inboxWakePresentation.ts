import { promptLine } from "@/lib/agents/promptLine";
import { t } from "@/lib/i18n";
import {
	type InboxSender,
	showInboxMessage,
	showInboxWake,
} from "@/lib/interactions/inboxWakeMessages";
import type { InboxWakeV1 } from "@/lib/interactions/inboxWakeReads";
import { remoteSenderName } from "@/lib/interactions/remoteSender";
import type { InboxWakeReceiptV1 } from "@/lib/ipc/inboxWakeReceipt";

/** One inbox message in a conversation: who sent it, and its title in one
 * line above its text, in the app's words. */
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

/** The sender in the app's words. */
function senderName(sender: InboxSender): string {
	switch (sender.kind) {
		case "remote":
			return remoteSenderName(sender.remote);
		case "agent":
			return sender.name;
		case "label":
			return t("agents.heldPrompts.labelSender", { label: sender.label });
		case "unnamed_agent":
			return t("agents.heldPrompts.unnamedAgent");
	}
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
			: message && showInboxMessage(message, () => undefined).title;
	return (told && promptLine(told)) || inboxWakeLabel(wake.messages);
}

/** What a wake's row says ([`showInboxWake`]), in the app's words. Senders
 * are named by `agentName`, this app's name for the Agent the backend
 * recorded. */
export function presentInboxWake(
	wake: InboxWakeV1,
	receipt: InboxWakeReceiptV1 | undefined,
	agentName: (agentId: string) => string | undefined,
): InboxWakePresentation {
	const shown = showInboxWake(wake.messages, receipt?.messages, agentName);
	return {
		count: shown.count,
		messages: shown.messages.map(({ sender, title, ...message }) => ({
			...message,
			...(sender ? { sender: senderName(sender) } : {}),
			title: title || t("agents.chat.inbox.message"),
		})),
	};
}
