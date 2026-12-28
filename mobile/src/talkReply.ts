/**
 * Replying to one message in a Work conversation (#4837): formats the quoted
 * message via the shared `@/lib/team/messageQuote` helper, renders the quote
 * inside a message bubble and the removable quote bar above the composer input,
 * and builds the quiet Reply action under each message.
 */

import { type MessageQuote, messageQuote } from "@/lib/team/messageQuote";
import { isSentSecret, type PrincipalId, type TeamMessage } from "@/lib/team/teamModel";
import iconReply from "./assets/icon-reply.svg";
import iconX from "./assets/icon-x.svg";
import { type CopyText, createCopyButtons } from "./copyButton";
import { element, glyph, withMessageLang } from "./dom";
import { t } from "./i18n";

const GONE = {
	deleted: "talk.deleted",
	removed: "team.message.removed",
	earlier: "chat.quoteEarlier",
} as const;

/** Quote of `seq` among `messages`, hiding the body of a sent secret. */
export function talkQuote(messages: readonly TeamMessage[] | undefined, seq: number): MessageQuote {
	const quote = messageQuote(messages, seq);
	if (quote.is !== "words") return quote;
	const answered = messages?.find((each) => each.seq === seq);
	if (answered && isSentSecret(answered) && answered.editedAtMs === undefined)
		return { ...quote, words: t("talk.secret.value") };
	return quote;
}

/** One-line text for a quoted message, matching desktop `TeamMessageQuote`. */
export function talkQuoteText(
	quote: MessageQuote,
	authorName: (principal: PrincipalId) => string,
): string {
	if (quote.is !== "words") return t(GONE[quote.is]);
	return t("team.message.quote", { name: authorName(quote.author), words: quote.words });
}

/** The quoted message shown at the top of a reply bubble. */
export function talkQuoteLine(
	quote: MessageQuote,
	authorName: (principal: PrincipalId) => string,
	onGo?: () => void,
): HTMLElement {
	const text = talkQuoteText(quote, authorName);
	if (quote.is === "words" && onGo) {
		const button = element("button", "chat__quote talk__quote-link");
		button.type = "button";
		button.title = text;
		const label = withMessageLang(element("span", "talk__quote-text", text), quote.words);
		button.append(label);
		button.addEventListener("click", onGo);
		return button;
	}
	const block = element(
		"blockquote",
		quote.is === "words" ? "chat__quote" : "chat__quote talk__quote--gone",
		text,
	);
	return quote.is === "words" ? withMessageLang(block, quote.words) : block;
}

/** Notices tied to a reply target, cleared when the target changes or is dropped. */
export const REPLY_PROBLEMS: ReadonlySet<string> = new Set([
	"talk.refused.replyUpdate",
	"team.message.notHere",
	"talk.refused.replyNotAllowed",
]);

/** Whole-message Copy action for a Work conversation, preserving check feedback across row redraws. */
export function createTalkCopy(copyText: CopyText, now: () => number = Date.now) {
	const copies = createCopyButtons(now);
	return {
		button(id: string, text: string): HTMLButtonElement {
			return copies.button({
				key: id,
				text,
				label: t("common.copy"),
				className: "talk__action talk__copy",
				glyphPx: 16,
				copyText,
			});
		},
		dispose: () => copies.dispose(),
	};
}

/** Quiet Reply icon button under a message, with the word kept as its accessible name. */
export function replyButton(
	seq: number,
	active: boolean,
	onClick: () => void,
	disabled = false,
): HTMLButtonElement {
	const button = element("button", "talk__action talk__reply");
	button.type = "button";
	button.dataset.replySeq = String(seq);
	button.disabled = disabled;
	button.setAttribute("aria-label", t("team.message.answer"));
	button.setAttribute("aria-pressed", String(active));
	button.append(glyph(iconReply, 16));
	button.addEventListener("click", onClick);
	return button;
}

/** Arranges caption and Copy/Reply actions in the message meta row. */
export function talkMetaNodes(
	role: "agent" | "user",
	captionEl: HTMLElement | undefined,
	copyEl: HTMLButtonElement | undefined,
	replyEl: HTMLButtonElement | undefined,
): Node[] {
	const actions = [copyEl, replyEl].filter((node): node is HTMLButtonElement => node !== undefined);
	const group = actions.length > 0 ? element("span", "talk__actions") : undefined;
	if (group) group.append(...actions);
	const ordered = role === "agent" ? [captionEl, group] : [group, captionEl];
	return ordered.filter((node): node is HTMLElement => node !== undefined);
}

/** Keeps the chosen reply target while new text or files remain; clears a settled quote when empty. */
export function settledReplyTarget(
	current: number | undefined,
	settled: number | undefined,
	hasRemaining: boolean,
): number | undefined {
	return !hasRemaining && settled !== undefined && current === settled ? undefined : current;
}

/** Syncs every rendered Reply button's pressed and disabled state in place. */
export function syncReplyButtons(
	container: HTMLElement,
	replyTo: number | undefined,
	disabled: boolean,
): void {
	for (const button of container.querySelectorAll<HTMLButtonElement>(".talk__reply")) {
		button.disabled = disabled;
		button.setAttribute("aria-pressed", String(button.dataset.replySeq === String(replyTo)));
	}
}

export interface ReplyBarTarget {
	readonly seq: number;
	readonly quote: MessageQuote;
	readonly authorName: (principal: PrincipalId) => string;
}

/** Removable quote bar sitting above the composer's text input. */
export function createReplyBar({
	onGo,
	onClear,
}: {
	readonly onGo: (seq: number) => void;
	readonly onClear: () => void;
}) {
	let target: ReplyBarTarget | undefined;
	const root = element("div", "talk__reply-bar");
	root.hidden = true;
	const icon = glyph(iconReply, 14, "talk__reply-bar-icon");
	const quoteButton = element("button", "talk__reply-bar-quote");
	quoteButton.type = "button";
	quoteButton.addEventListener("click", () => {
		if (target && target.quote.is === "words") onGo(target.seq);
	});
	const clear = element("button", "talk__reply-bar-clear");
	clear.type = "button";
	clear.setAttribute("aria-label", t("team.composer.replyDrop"));
	clear.append(glyph(iconX, 14));
	clear.addEventListener("click", onClear);
	root.append(icon, quoteButton, clear);

	return {
		root,
		show(next: ReplyBarTarget | undefined): void {
			target = next;
			root.hidden = next === undefined;
			if (!next) return;
			const text = talkQuoteText(next.quote, next.authorName);
			quoteButton.textContent = text;
			quoteButton.title = text;
			const gone = next.quote.is !== "words";
			quoteButton.classList.toggle("talk__reply-bar-quote--gone", gone);
			quoteButton.disabled = gone;
			if (next.quote.is === "words") withMessageLang(quoteButton, next.quote.words);
			else quoteButton.removeAttribute("lang");
		},
	};
}
