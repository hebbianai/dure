// What an inbox wake told its agent about, as a conversation shows it: who
// sent each message and its title above its text, in words of no app's own.
// The desktop (`inboxWakePresentation.ts`) and the phone
// (`mobile/src/chatInboxWakeRow.ts`) word the sender and the fallbacks
// themselves.

import { splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import {
	opening,
	remoteAgentName,
	remoteQuote,
} from "@/lib/interactions/framedMessage";
import type {
	InboxWakeMessageV1,
	InboxWakeRemoteSenderV1,
} from "@/lib/ipc/inboxWakeReceipt";

/** What a view knows of one message a wake told its agent about: the
 * backend's answer to the app's read (`interaction.wake.inspect`), or a
 * phone's chat entry. */
export type InboxWakeMessageFacts = Pick<
	InboxWakeMessageV1,
	"interactionId" | "agentId" | "label" | "remote" | "framed" | "title" | "text"
>;

/** Who sent a message: an agent on another backend, as this computer's link
 * there read it; an Agent named here or by the `dure send` header; the label
 * the sender chose; or an Agent with no name here. None of them is an
 * authenticated identity. */
export type InboxSender =
	| { readonly kind: "remote"; readonly remote: InboxWakeRemoteSenderV1 }
	| { readonly kind: "agent"; readonly name: string }
	| { readonly kind: "label"; readonly label: string }
	| { readonly kind: "unnamed_agent" };

/** One message: who sent it, and its title in one line above its text. */
export interface InboxMessageShown {
	readonly key: string;
	/** Absent when the sender is unknown. */
	readonly sender?: InboxSender;
	/** Empty when nothing names the message: the view says one arrived. */
	readonly title: string;
	/** The message below its title; empty when the title says it all. */
	readonly text: string;
}

export interface InboxWakeShown {
	/** How many messages the wake stands for. */
	readonly count: number;
	/** The messages the computer named, oldest first; none when it could not. */
	readonly messages: readonly InboxMessageShown[];
}

/** The remote agent, unquoted since no sender claimed it; else `agentName`
 * for the Agent the backend recorded, else the name `dure send` put ahead of
 * the message when it was sent (an Agent since removed, or a message from
 * before senders were recorded), else the sender's label. */
function inboxSender(
	{ agentId, label, remote }: InboxWakeMessageFacts,
	header: ReturnType<typeof splitDureSendHeader>,
	agentName: (agentId: string) => string | undefined,
): InboxSender | undefined {
	if (remote) return { kind: "remote", remote };
	const name =
		(agentId === undefined ? undefined : agentName(agentId)) ??
		header?.agentName;
	if (name) return { kind: "agent", name };
	if (label !== undefined) return { kind: "label", label };
	return agentId === undefined ? undefined : { kind: "unnamed_agent" };
}

/** A message a link framed around another machine's text: what was
 * written, when the message ends with it, as a remote agent's message and a
 * relayed one do. Otherwise a child Run's result, titled by what the child
 * did, in this computer's backend's words, and opening onto the start of
 * its answer. */
function framedShown(message: InboxWakeMessageFacts): {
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

/** What a message says to a person: one its agent's person sent in Work is
 * their words and the names of their files, without the instructions for
 * answering that its agent was given. */
function readableText(text: string): string {
	const { body, attachments } = splitPromptAttachments(text);
	const files = attachments.map(({ fileName }) => `- ${fileName}`).join("\n");
	return [body, files].filter(Boolean).join("\n\n");
}

/** `dure send` titles a message with only its header, so such a message is
 * titled by its own first line. A body that opens with its title shows from
 * the next line, so the title never reads twice. A message from an agent on
 * another backend shows what that agent wrote, titled by its first line,
 * never the frame a backend here wrote around it for the agent, which names
 * the sender, and a relaying computer, by ID. */
export function showInboxMessage(
	message: InboxWakeMessageFacts,
	agentName: (agentId: string) => string | undefined,
): InboxMessageShown {
	const header = splitDureSendHeader(message.title);
	const sender = inboxSender(message, header, agentName);
	const shown = message.framed
		? framedShown(message)
		: {
				title: (header ? header.body : message.title).trim(),
				text: readableText(message.text),
			};
	const body = opening(shown.text);
	const title = shown.title || body.line;
	return {
		key: message.interactionId,
		...(sender ? { sender } : {}),
		title,
		text: body.line && body.line === title ? body.rest : shown.text,
	};
}

/** A wake of `count` messages, as `told` names them. A wake for one message
 * is that message's, the first named; a digest counts its backlog as its
 * prompt did. */
export function showInboxWake(
	count: number,
	told: readonly InboxWakeMessageFacts[] | undefined,
	agentName: (agentId: string) => string | undefined,
): InboxWakeShown {
	const messages = told ?? [];
	return {
		count,
		messages: (count === 1 ? messages.slice(0, 1) : messages).map((message) =>
			showInboxMessage(message, agentName),
		),
	};
}
