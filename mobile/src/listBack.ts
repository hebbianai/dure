/** A conversation's back, which opens the Work list (#3089), with the count
 * of what waits there beside its chevron: a count, not a dot, says how much. */

import iconChevronLeft from "./assets/icon-chevron-left.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";

/** A plain chevron back button to another screen (not the Work list). */
export function backButton(back: () => void, className = "icon-tap"): HTMLButtonElement {
	const button = element("button", className);
	button.type = "button";
	button.setAttribute("aria-label", t("뒤로"));
	button.append(glyph(iconChevronLeft, 20));
	button.addEventListener("click", back);
	return button;
}

export function listBack(back: () => void, waiting = 0, className = "icon-tap"): HTMLButtonElement {
	const button = backButton(back, `${className} list-back`);
	countListBack(button, waiting);
	return button;
}

/** Sets what a back from `listBack` counts, as the list changes under an open
 * conversation: redrawing the conversation would lose its field's focus. */
export function countListBack(button: HTMLElement, waiting: number): void {
	button.setAttribute("aria-label", waiting > 0 ? t("work.back.waiting", { n: waiting }) : t("뒤로"));
	button.classList.toggle("list-back--waiting", waiting > 0);
	button.querySelector(".list-back__count")?.remove();
	if (waiting > 0) button.append(element("span", "list-back__count", String(waiting)));
}
