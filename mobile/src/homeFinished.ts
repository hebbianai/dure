/**
 * Home's Has a result section: the newest results for the person from the
 * last day, under Needs you and above the list, each with the first line of
 * its agent's last answer, so a result is read without opening every agent.
 * Dure knows a turn finished, not that the work is done, so it never says
 * "done".
 *
 * Which results count is `homeProjection.recentlyFinished`; their answers
 * are read by `finalResponses.ts`. This file only draws the cards that have
 * one, up to `RECENTLY_FINISHED_LIMIT`: an agent whose turn left no answer, or
 * whose answer has not arrived yet, stays in the list below only.
 *
 * Each card is dismissed by the close glyph after its time or by swiping it
 * left (`swipeDismiss.ts`). There is no undo: dismissing hides a summary, and
 * the agent stays in the list. The last card takes the section with it.
 */

import iconX from "./assets/icon-x.svg";
import { element, glyph } from "./dom";
import { homeCardHead, homeCardSection } from "./homeCard";
import { type FinishedCard, RECENTLY_FINISHED_LIMIT } from "./homeProjection";
import { t } from "./i18n";
import { relativeTime } from "./relativeTime";
import type { UnifiedSource } from "./allSessions";
import { bindSwipeDismiss, leaveCard } from "./swipeDismiss";
import "./homeFinished.css";

/** The section, or nothing when no finished agent has an answer to show.
 * Without `dismissFinished` the cards only open. */
export function renderRecentlyFinished(
	cards: readonly FinishedCard[],
	answers: Readonly<Record<string, string>>,
	now: number,
	actions: {
		readonly open: (source: UnifiedSource) => void;
		readonly dismissFinished?: (card: FinishedCard) => void;
	},
): HTMLElement | undefined {
	const shown = cards.filter((card) => answers[card.key]).slice(0, RECENTLY_FINISHED_LIMIT);
	if (shown.length === 0) return undefined;
	const items = shown.map((card) => renderCard(card, answers[card.key], now, actions.open));
	const section = homeCardSection("finished", t("home.finished.title"), items);
	const dismiss = actions.dismissFinished;
	if (dismiss)
		shown.forEach((card, index) => {
			const item = items[index];
			const swipe = { key: card.key, dismiss: () => dismiss(card), group: ".finished" };
			bindSwipeDismiss(item, swipe);
			item.append(dismissButton(card, () => leaveCard(item, swipe)));
		});
	return section;
}

function renderCard(
	card: FinishedCard,
	answer: string,
	now: number,
	open: (source: UnifiedSource) => void,
): HTMLElement {
	const item = element("li", "finished__card");
	// Not `data-session-id`: that names the list row's button.
	item.dataset.finished = card.view.row.sessionId;
	const button = element("button", "finished__open");
	button.type = "button";
	const head = homeCardHead(card.view);
	if (card.view.activityAt !== undefined)
		head.append(
			element("span", "finished__when", relativeTime(card.view.activityAt, now)),
		);
	button.append(head, element("span", "finished__answer", answer));
	button.addEventListener("click", () => open(card.source));
	item.append(button);
	return item;
}

/** The muted close glyph at the end of the card's head line. It draws at the
 * head's icon size and takes a full tap target from the card's padding. */
function dismissButton(card: FinishedCard, leave: () => void): HTMLElement {
	const button = element("button", "finished__dismiss");
	button.type = "button";
	button.setAttribute("aria-label", t("home.finished.dismiss", { agent: card.view.row.title }));
	button.append(glyph(iconX, 16));
	button.addEventListener("click", leave);
	return button;
}
