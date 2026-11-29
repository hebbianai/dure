/**
 * A fenced code block in the agent's answer, with a copy button at its
 * top-right (#952): the phone's counterpart of the desktop's
 * `MarkdownCodeBlock`. A long command scrolls sideways inside its block, so
 * selecting it with a finger is awkward; one tap copies the block's exact text.
 *
 * The button always shows: the phone has no hover. It sits beside the
 * scrolling `pre`, not in it, so it stays put while a long line scrolls under
 * it. A copy confirms in place with the check for `COPY_FEEDBACK_MS`, as on
 * the desktop; a refusal is the caller's to say (`CopyText`).
 */

import { COPY_FEEDBACK_MS } from "@/lib/ui/copyFeedback";
import iconCheck from "./assets/icon-check.svg";
import iconCopy from "./assets/icon-copy.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";

/**
 * Put text on the clipboard; resolves whether the clipboard took it. When it
 * did not, the caller has already said so — the text on screen stays
 * selectable, which is the copy that always works.
 */
export type CopyText = (text: string) => Promise<boolean>;

const GLYPH_PX = 14;

/**
 * The last copy and when its check goes.
 *
 * Module state on purpose: a chat redraws its rows whenever its conversation
 * changes — on every streamed word while an agent answers — and a block drawn
 * again within the check's time must still show it.
 */
let lastCopy: { readonly text: string; readonly until: number } | undefined;

export function codeBlock(text: string, copyText: CopyText): HTMLElement {
	const pre = element("pre", "chat__code");
	pre.append(element("code", undefined, text));

	const copy = element("button", "chat__code-copy");
	copy.type = "button";
	copy.setAttribute("aria-label", t("chat.copyCode"));
	let revert: ReturnType<typeof setTimeout> | undefined;
	const show = () => {
		clearTimeout(revert);
		const left = lastCopy?.text === text ? lastCopy.until - Date.now() : 0;
		copy.replaceChildren(glyph(left > 0 ? iconCheck : iconCopy, GLYPH_PX));
		if (left > 0) revert = setTimeout(show, left);
	};
	const press = async () => {
		const copied = await copyText(text);
		if (copied) lastCopy = { text, until: Date.now() + COPY_FEEDBACK_MS };
		else if (lastCopy?.text === text) lastCopy = undefined;
		show();
	};
	copy.addEventListener("click", () => void press());
	show();

	const block = element("div", "chat__code-block");
	block.append(pre, copy);
	return block;
}
