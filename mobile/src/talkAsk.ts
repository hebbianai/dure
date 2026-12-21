/**
 * What a conversation with an agent shows of what that agent asks the person
 * (#3113): its approval or question, above the box, as the Work list's row
 * for it shows it (`workWaits.ts`). A tap on the alert about it opens that
 * conversation (`alertTaps.ts`).
 *
 * Which agent a conversation is with, and what the agent waits on, is the
 * Work list's (`workList.ts`). The card goes once the computer's listing no
 * longer says the agent waits, or once the computer took this phone's answer,
 * as the row does: nothing here decides that a request was answered.
 */

import type { RecentListRow } from "@/lib/team/recentConversations";
import type { ApprovalAnswer } from "./chat";
import { element } from "./dom";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { drawParts } from "./textParts";
import { type WorkList, workItems } from "./workList";
import {
	needsYouKey,
	renderApprovalRow,
	type WaitActions,
	waitParts,
	waitShown,
	waitsOnApproval,
} from "./workWaits";
import "./workList.css";

/** Whether the agent asks the person something its conversation shows: an
 * approval, or an answer it waits for. Any other wait, such as an error or
 * an exit, stays on its row and its agent's screen. */
export function asksInTalk(card: NeedsYouCard): boolean {
	return card.status.kind === "approval" || card.status.kind === "input";
}

/** What the agent of the conversation `talkKey` (`recentKey`) asks there, or
 * nothing. */
export function talkAsk(list: WorkList, talkKey: string): NeedsYouCard | undefined {
	const card = workItems(list).find((item) => item.talk?.key === talkKey)?.card;
	return card && asksInTalk(card) ? card : undefined;
}

/** The conversation with the agent of home's row `rowKey` while that agent
 * asks the person something there, or nothing: an alert about the agent opens
 * its screen then. */
export function askingTalk(list: WorkList, rowKey: string): RecentListRow | undefined {
	const item = workItems(list).find((each) => each.view?.row.key === rowKey);
	return item?.talk && item.card && asksInTalk(item.card) ? item.talk : undefined;
}

/**
 * The card above the box, or none once there is nothing to show. An approval
 * is the row's own (`renderApprovalRow`): Allow and Deny where the computer
 * takes them from the phone, else why not and Open the terminal. A question
 * says what the row says it waits for, and opens the agent, where it is
 * answered.
 */
export function renderTalkAsk(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: WaitActions,
): HTMLElement | undefined {
	if (waitsOnApproval(card)) {
		if (!waitShown(card, answers)) return undefined;
		// The conversation's header names the agent already.
		const head = element("div", "work-approval__head");
		head.append(element("span", "work-approval__tag", t("agents.status.approvalRequired")));
		return renderApprovalRow(card, answers, actions, head);
	}
	const item = element("li", "needs-you__card talk-ask");
	item.dataset.request = needsYouKey(card);
	const line = element("div", "needs-you__line");
	const ask = element("p", "needs-you__ask");
	ask.append(...drawParts(waitParts(card)));
	const open = element("button", "needs-you__action needs-you__action--primary", t("home.needsYou.open"));
	open.type = "button";
	open.addEventListener("click", () => actions.open(card.view.row.source));
	line.append(ask, open);
	item.append(line);
	return item;
}
