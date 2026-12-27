import iconArrowUp from "./assets/icon-arrow-up.svg";
import iconX from "./assets/icon-x.svg";
import type { HubSessions } from "./allSessions";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { phoneUpdateSource, waitsForStore } from "./appStore";
import type { UnreadHubs } from "./hubs";
import {
	type DismissiblePhoneUpdate,
	type PhoneUpdateNotice,
	phoneUpdateMessage,
	phoneUpdateNotice,
} from "./phoneUpdate";
import "./phoneUpdateView.css";

export interface PhoneUpdateActions {
	/** Hands a link to the system browser. Without it, the line offers no Update. */
	readonly openLink?: (url: string) => void;
	/** Puts the line away until one of its computers serves something newer. */
	readonly dismissPhoneUpdate?: (notice: DismissiblePhoneUpdate) => void;
}

/**
 * The line (#1923), in the quiet type of the silent computer's
 * (`renderSilentComputerNotice`): which computers have what this version
 * can't show, Update where there is an update to go to, and a close unless it says
 * why a computer is missing.
 */
function renderPhoneUpdateNotice(
	notice: PhoneUpdateNotice,
	store: string | undefined,
	actions: PhoneUpdateActions,
): HTMLElement {
	const message = phoneUpdateMessage(notice);
	const words = element("span", "phone-update__words", t(message.id, message.values));
	const { openLink, dismissPhoneUpdate } = actions;
	if (store && openLink) {
		const update = element("button", "phone-update__update", t("home.phoneUpdate.update"));
		update.type = "button";
		update.addEventListener("click", () => openLink(store));
		words.append(" ", update);
	}
	return computerNotice(iconArrowUp, words, dismissPhoneUpdate && notice.kind === "features"
		? () => dismissPhoneUpdate(notice) : undefined);
}

export function computerNotice(icon: string, words: HTMLElement, dismiss?: () => void) {
	const line = element("p", "phone-update");
	const mark = element("span", "phone-update__mark");
	mark.append(glyph(icon, 12));
	line.append(mark, words);
	if (dismiss) {
		const close = element("button", "phone-update__close");
		close.type = "button";
		close.setAttribute("aria-label", t("common.close"));
		close.append(glyph(iconX, 12));
		close.addEventListener("click", dismiss);
		line.append(close);
	}
	return line;
}

/**
 * Home's line for the paired computers that have features this version can't
 * show, or whose lists it can't read, if any.
 */
export function renderPhoneUpdateLine(
	hubs: readonly HubSessions[],
	outdated: UnreadHubs["outdated"],
	actions: PhoneUpdateActions,
): HTMLElement | undefined {
	const source = phoneUpdateSource();
	const notice = phoneUpdateNotice(hubs, outdated, source);
	// Update only where there is an update to go to.
	const page = waitsForStore(source) ? undefined : source.page;
	return notice && renderPhoneUpdateNotice(notice, page, actions);
}
