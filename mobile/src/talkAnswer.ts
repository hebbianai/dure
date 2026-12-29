/**
 * An answer to an agent (#2824) between the field and the computer: what it
 * says, the files it carries and the name it is sent under.
 */

import type { ComposerItem } from "./composerPictures";
import { type PersonalCommand, UNSURE } from "./personalCommands";
import type { Answer } from "./personalKept";
import { settledReplyTarget } from "./talkReply";

export const UNREACHABLE = "talk.refused.unreachable";
export const UNCONFIRMED = "talk.refused.unconfirmed";
export const FILES_LOST = "talk.filesLost";

/** Why an answer was not taken, in words. An answer the phone could not send
 * at all has no reason. */
const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, UNREACHABLE],
	...[...UNSURE].map((reason) => [reason, UNCONFIRMED] as const),
	["invalid_body.too_long", "talk.refused.tooLong"],
	["unknown_message", "team.message.notHere"],
	["computer.phone_not_allowed", "talk.refused.replyNotAllowed"],
]);

export const refusedKey = (reason: string | undefined, replyTo?: number) =>
	replyTo !== undefined && reason === "computer.invalid_request"
		? "talk.refused.replyUpdate"
		: (REFUSED_TEXT.get(reason) ?? "talk.refused.other");

/** What was typed after the answer, or `undefined` where it isn't there as it was sent. */
export function after(answer: string, typed: string): string | undefined {
	if (answer === "") return typed;
	if (typed.trim() === answer) return "";
	return typed.startsWith(`${answer}\n`) ? typed.slice(answer.length + 1) : undefined;
}

/** What an answer says, the files it carries, and the message it replies to. */
export interface Said {
	readonly text: string;
	readonly items: readonly ComposerItem[];
	readonly replyTo?: number;
}

/** One on its way, under its name. */
export interface Sending extends Said {
	readonly answer: Answer;
}

export type Arrival = "unknown" | "arrived" | "absent";

const idsOf = (items: readonly ComposerItem[]) => items.map(({ id }) => id);

export function named(clientId: string, { text, items, replyTo }: Said): Sending {
	const files = items.length > 0 ? { files: idsOf(items) } : {};
	const target = replyTo !== undefined ? { replyTo } : {};
	return { text, items, ...target, answer: { text, clientId, ...files, ...target } };
}

/** A reply in words, whether typed or chosen. */
export function answerPost(conversation: string, own: Sending, seq: number, attachments: readonly string[] = []): PersonalCommand {
	return {
		do: "post",
		conversation,
		body: own.text,
		clientId: own.answer.clientId,
		...(seq > 0 ? { readThrough: seq } : {}),
		...(attachments.length > 0 ? { attachments } : {}),
		...(own.replyTo !== undefined ? { answers: { seq: own.replyTo } } : {}),
	};
}

/** What was added in the field since an unconfirmed answer that arrived. */
export function afterArrival(unconfirmed: Answer, said: Said): Said & { readonly why?: string } {
	const items = said.items.filter(({ id }) => !unconfirmed.files?.includes(id));
	const added = after(unconfirmed.text, said.text)?.trim();
	// It had files, and only others are here: they may be the same, attached again.
	const anew = unconfirmed.files !== undefined && items.length > 0 && items.length === said.items.length;
	const something = added !== undefined && !anew && (added !== "" || items.length > 0);
	const remainingText = added ?? said.text;
	const remainingReply = settledReplyTarget(
		said.replyTo,
		unconfirmed.replyTo,
		something || remainingText.trim() !== "" || items.length > 0,
	);
	return {
		text: remainingText,
		items,
		...(remainingReply !== undefined ? { replyTo: remainingReply } : {}),
		...(something ? {} : { why: "talk.refused.arrived" }),
	};
}

/** Whether the field holds that answer still, words, files and reply target. */
export const isSame = (answer: Answer | undefined, { text, items, replyTo }: Said) =>
	answer?.text === text &&
	(answer.files ?? []).join() === idsOf(items).join() &&
	answer.replyTo === replyTo;
