/**
 * An answer to an agent (#2824) between the field and the computer: what it
 * says, the files it carries and the name it is sent under.
 */

import type { ComposerItem } from "./composerPictures";
import { UNSURE } from "./personalCommands";
import type { Answer } from "./personalKept";

export const UNREACHABLE = "talk.refused.unreachable";
export const UNCONFIRMED = "talk.refused.unconfirmed";
export const FILES_LOST = "talk.filesLost";

/** Why an answer was not taken, in words. An answer the phone could not send
 * at all has no reason. */
export const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, UNREACHABLE],
	...[...UNSURE].map((reason) => [reason, UNCONFIRMED] as const),
	["invalid_body.too_long", "talk.refused.tooLong"],
	["unknown_message", "team.message.notHere"],
	["computer.phone_not_allowed", "talk.refused.replyNotAllowed"],
]);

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

const idsOf = (items: readonly ComposerItem[]) => items.map(({ id }) => id);

export function named(clientId: string, { text, items, replyTo }: Said): Sending {
	const files = items.length > 0 ? { files: idsOf(items) } : {};
	const target = replyTo !== undefined ? { replyTo } : {};
	return { text, items, ...target, answer: { text, clientId, ...files, ...target } };
}

/** Whether the field holds that answer still, words, files and reply target. */
export const isSame = (answer: Answer | undefined, { text, items, replyTo }: Said) =>
	answer?.text === text &&
	(answer.files ?? []).join() === idsOf(items).join() &&
	answer.replyTo === replyTo;
