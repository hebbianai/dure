/**
 * Shared imperative copy-button helper for mobile views (`chatCodeBlock.ts`,
 * `talkReply.ts`): swaps the copy glyph for a check for `COPY_FEEDBACK_MS`,
 * preserves the check across row redraws for the same key, and cancels or
 * skips timers after `dispose()`.
 */

import { COPY_FEEDBACK_MS } from "@/lib/ui/copyFeedback";
import iconCheck from "./assets/icon-check.svg";
import iconCopy from "./assets/icon-copy.svg";
import { element, glyph } from "./dom";

/**
 * Put text on the clipboard; resolves whether the clipboard took it. When it
 * did not, the caller has already said so — the text on screen stays
 * selectable, which is the copy that always works.
 */
export type CopyText = (text: string) => Promise<boolean>;

export interface CopyButtonOptions {
	readonly key: string;
	readonly text: string;
	readonly label: string;
	readonly className: string;
	readonly glyphPx: number;
	readonly copyText: CopyText;
}

export function createCopyButtons(now: () => number = () => Date.now()) {
	let lastCopy: { readonly key: string; readonly until: number } | undefined;
	const timers = new Set<ReturnType<typeof setTimeout>>();
	let disposed = false;

	return {
		button({ key, text, label, className, glyphPx, copyText }: CopyButtonOptions): HTMLButtonElement {
			const button = element("button", className);
			button.type = "button";
			button.setAttribute("aria-label", label);
			let revert: ReturnType<typeof setTimeout> | undefined;
			const clearRevert = () => {
				if (revert === undefined) return;
				clearTimeout(revert);
				timers.delete(revert);
				revert = undefined;
			};
			const show = () => {
				clearRevert();
				const left = !disposed && lastCopy?.key === key ? lastCopy.until - now() : 0;
				const copied = left > 0;
				button.replaceChildren(glyph(copied ? iconCheck : iconCopy, glyphPx));
				if (copied) button.dataset.copied = "true";
				else delete button.dataset.copied;
				if (copied) {
					revert = setTimeout(show, left);
					timers.add(revert);
				}
			};
			const press = async () => {
				const copied = await copyText(text);
				if (disposed) return;
				if (copied) lastCopy = { key, until: now() + COPY_FEEDBACK_MS };
				else if (lastCopy?.key === key) lastCopy = undefined;
				show();
			};
			button.addEventListener("click", () => void press());
			show();
			return button;
		},
		dispose(): void {
			disposed = true;
			for (const timer of timers) clearTimeout(timer);
			timers.clear();
		},
	};
}
