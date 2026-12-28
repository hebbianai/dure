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

import { type CopyText, createCopyButtons } from "./copyButton";
import { element } from "./dom";
import { t } from "./i18n";

export type { CopyText };

const GLYPH_PX = 14;

/**
 * Module state on purpose: a chat redraws its rows whenever its conversation
 * changes — on every streamed word while an agent answers — and a block drawn
 * again within the check's time must still show it.
 */
const codeCopy = createCopyButtons();

export function codeBlock(text: string, copyText: CopyText): HTMLElement {
	const pre = element("pre", "chat__code");
	pre.append(element("code", undefined, text));

	const copy = codeCopy.button({
		key: text,
		text,
		label: t("chat.copyCode"),
		className: "chat__code-copy",
		glyphPx: GLYPH_PX,
		copyText,
	});

	const block = element("div", "chat__code-block");
	block.append(pre, copy);
	return block;
}
