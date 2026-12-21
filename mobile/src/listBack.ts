/** A conversation's back, which opens the Work list (#3089), with the count
 * of what waits there beside its chevron: a count, not a dot, says how much. */

import iconChevronLeft from "./assets/icon-chevron-left.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";

export function listBack(back: () => void, waiting = 0, className = "icon-tap"): HTMLButtonElement {
	const button = element("button", className);
	button.type = "button";
	button.setAttribute("aria-label", waiting > 0 ? t("work.back.waiting", { n: waiting }) : t("뒤로"));
	button.append(glyph(iconChevronLeft, 20));
	if (waiting > 0) {
		button.classList.add("list-back--waiting");
		button.append(element("span", "list-back__count", String(waiting)));
	}
	button.addEventListener("click", back);
	return button;
}
