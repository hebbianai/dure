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
 *
 * In the same place it says that the agent goes on by itself after a fault
 * that passes (#4529), and offers the desktop's two choices where the
 * computer takes them from the phone (`faultChoices.ts`).
 */

import { type RecentListRow, recentKey } from "@/lib/team/recentConversations";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import type { ChatRequestAnswer } from "./agentChatPending";
import type { AgentChatAnswer } from "./agentChatPendingWire";
import type { UnifiedSource } from "./allSessions";
import { type ApprovalAnswer, opensChatOnly } from "./chat";
import { element } from "./dom";
import type { HomeAnswer } from "./homeApprovalAnswer";
import type { FaultChoiceState, FaultChoices } from "./faultChoices";
import { goesOnAfterFault, type NeedsYouCard } from "./homeProjection";
import { accountId } from "./hostAccounts";
import { currentLanguage, t } from "./i18n";
import { createRequestPresses } from "./requestPress";
import { drawParts } from "./textParts";
import { projectWork, type WorkItem, type WorkList, workItems } from "./workList";
import {
	needsYouKey,
	renderApprovalRow,
	renderFailureRow,
	renderQuestionRow,
	stoppedAtLimit,
	type WaitActions,
	waitParts,
	waitShown,
	waitsInline,
	waitsOnApproval,
	wireCardOpen,
} from "./workWaits";
import "./workList.css";

/** What home lists, as the Work list is made of it (`projectWork`). */
export type WorkListing = Parameters<typeof projectWork>[0];

/** The Work list as it is drawn now. */
export const workNow = (listing: WorkListing): WorkList => projectWork(listing).list;

/** What of the app a conversation's card reads and acts through: the Work
 * list's own answers, so its row and the card answer as one. */
export interface TalkAskApp {
	readonly listing: () => WorkListing;
	/** This phone's answers to terminal agents' approvals and questions, by `needsYouKey`. */
	readonly answers: () => Readonly<Record<string, ApprovalAnswer>>;
	/** This phone's answers to chat-owned agent requests, by `needsYouKey`. */
	readonly chatAnswers?: () => Readonly<Record<string, ChatRequestAnswer>>;
	/** Opens the agent, or its terminal. */
	readonly open: (source: UnifiedSource, intent?: "terminal") => void;
	/** Answers the card, past the approval sheet. */
	readonly answer: (card: NeedsYouCard, picked: HomeAnswer) => Promise<void>;
	/** Answers a chat-owned agent's pending request in place (#2471). */
	readonly answerChat?: (card: NeedsYouCard, requestId: string, answer: AgentChatAnswer) => Promise<boolean>;
	/** Sends a chat-owned agent's failed message once more (#4290). */
	readonly retryTurn?: (card: NeedsYouCard) => Promise<boolean>;
	/** Opens the account switch of an agent a limit stopped (#4493). */
	readonly switchAccount?: WaitActions["switchAccount"];
	/** The model such an agent can go on with, and its press (#4621). */
	readonly modelOffer?: WaitActions["modelOffer"];
	/** The choice for an agent that goes on after a fault that passes (#4529). */
	readonly faultChoices?: () => FaultChoices | undefined;
}

/** Whether the agent asks the person something its conversation shows: an
 * approval, or an answer it waits for. An exit stays on its row and its
 * agent's screen. */
function asksInTalk(card: NeedsYouCard): boolean {
	return card.status.kind === "approval" || card.status.kind === "input";
}

/** Whether the conversation says why the agent's last turn failed (#4290): a
 * chat-owned agent's once its timeline was read. */
function failedInTalk({ status, view, failure }: NeedsYouCard): boolean {
	return status.kind === "error" && (failure !== undefined || !opensChatOnly(view.row.source.session));
}

/** What the row's agent asks that its conversation shows, its lead's to
 * answer first or not. */
function asked(item: WorkItem): NeedsYouCard | undefined {
	const card = item.card ?? item.asksLead;
	return card && asksInTalk(card) ? card : undefined;
}

/** The item of the conversation `talkKey` (`recentKey`). */
function talkItem(list: WorkList, talkKey: string): WorkItem | undefined {
	return workItems(list).find(({ talk, view }) => {
		if (!talk) return false;
		if (talk.key === talkKey) return true;
		// Another pairing can supply the next inbox read while this talk stays open.
		if (!view?.pairings) return false;
		const account = accountId(talk.source.id, view.pairings);
		for (const [id, holder] of view.pairings) {
			if (holder.hubId === account && recentKey(id, talk.row.conversation) === talkKey) return true;
		}
		return false;
	});
}

/** What the agent of the conversation `talkKey` asks there, or that its last
 * turn failed, or nothing. */
export function talkAsk(list: WorkList, talkKey: string): NeedsYouCard | undefined {
	const item = talkItem(list, talkKey);
	if (!item) return undefined;
	return asked(item) ?? (item.card && failedInTalk(item.card) ? item.card : undefined);
}

/** The conversation with the agent of home's row `rowKey` while that agent
 * asks the person something there, or is a terminal agent at its usage limit,
 * whose account is switched there (#4708). Else nothing: an alert about the
 * agent opens its screen then. */
export function askingTalk(list: WorkList, rowKey: string): RecentListRow | undefined {
	const item = workItems(list).find((each) => each.view?.row.key === rowKey);
	if (!item?.talk) return undefined;
	const { card } = item;
	const limited = card && !card.failure && !opensChatOnly(card.view.row.source.session) && stoppedAtLimit(card);
	return asked(item) || limited ? item.talk : undefined;
}

/** The way out of a conversation to the agent, normally to its terminal. */
export function talkOpenButton(open: () => void, label = t("chat.openTerminal")): HTMLButtonElement {
	const button = element("button", "needs-you__action needs-you__action--primary", label);
	button.type = "button";
	button.addEventListener("click", open);
	return button;
}

/**
 * The card above the box, or none once there is nothing to show. An approval
 * is the row's own (`renderApprovalRow`): Allow and Deny where the computer
 * takes them from the phone, else why not and Open the terminal. So is a
 * question answered in its row (`renderQuestionRow`). Any other question
 * says what the row says it waits for, and opens the agent, where it is
 * answered. The person is in the agent's conversation already, so the way
 * out is to its terminal, and says so; an agent its chat owns has none, and
 * opens as the row opens it.
 */
export function renderTalkAsk(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: WaitActions,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>> = {},
): HTMLElement | undefined {
	const { source } = card.view.row;
	const terminal = opensChatOnly(source.session) ? undefined : actions.openTerminal;
	const opens: WaitActions = terminal ? { ...actions, open: terminal, openLabel: t("chat.openTerminal") } : actions;
	if (card.status.kind === "error") {
		if (!waitShown(card, answers, chatAnswers)) return undefined;
		return renderFailureRow(card, terminal ? opens : { ...actions, openLabel: t("talk.openChat") }, chatAnswers);
	}
	if (waitsOnApproval(card)) {
		if (!waitShown(card, answers, chatAnswers)) return undefined;
		// The conversation's header names the agent already.
		const head = element("div", "work-approval__head");
		head.append(element("span", "work-approval__tag", t("agents.status.approvalRequired")));
		return renderApprovalRow(card, answers, opens, head, chatAnswers);
	}
	if (waitsInline(card)) {
		if (!waitShown(card, answers, chatAnswers)) return undefined;
		const head = element("div", "work-approval__head");
		head.append(element("span", "work-approval__tag", t("agents.status.awaitingInput")));
		return renderQuestionRow(card, answers, opens, head, chatAnswers);
	}
	const item = element("li", "needs-you__card talk-ask");
	item.dataset.request = needsYouKey(card);
	const openCard = () => opens.open(source);
	wireCardOpen(item, openCard);
	const line = element("div", "needs-you__line");
	const ask = element("p", "needs-you__ask");
	ask.append(...drawParts(waitParts(card)));
	line.append(ask, talkOpenButton(openCard, opens.openLabel ?? t("home.needsYou.open")));
	item.append(line);
	return item;
}

const FAULT_CAUSE: ReadonlyMap<string | undefined, string> = new Map([
	["connection_lost", "agents.recovery.fault.connectionLost"],
	["overloaded", "agents.recovery.fault.overloaded"],
	["server_error", "agents.recovery.fault.serverError"],
]);

/** The desktop's sentence for an agent that goes on by itself after a fault
 * that passes (`AgentContinuesLine`): why it was cut off, where its computer
 * says a cause this phone knows, and when it goes on. */
function renderGoesOn({ view }: WorkItem, now: number, choices: FaultChoices | undefined): HTMLElement | undefined {
	const goesOn = view && goesOnAfterFault(view, now);
	if (!goesOn) return undefined;
	const when = goesOn.atMs === undefined
		? t("agents.recovery.goesOnOnceReached")
		: t("agents.recovery.goesOnAt", { time: clockTimeLabel(goesOn.atMs, currentLanguage(), now) });
	const cause = FAULT_CAUSE.get(goesOn.cause);
	const words = element("p", undefined, cause ? t("agents.recovery.afterCause", { cause: t(cause), when }) : when);
	words.setAttribute("role", "status");
	const item = element("li", "needs-you__card talk-ask talk-ask--goes-on");
	item.append(words);
	const { source } = view.row;
	// Only the computer that named the wait can settle it: another way to the
	// same agent may lead the row.
	const attemptId = source.kind === "hub" ? source.session.presentation?.recoveryFault?.attemptId : undefined;
	if (choices && source.kind === "hub" && attemptId && attemptId === goesOn.attemptId) {
		appendFaultChoice(item, choices, source.hubId, attemptId);
	}
	return item;
}

/** What a press that did not go through says. */
const CHOICE_FAILED: Partial<Record<FaultChoiceState, string>> = {
	unavailable: "agentChat.refused.unavailable",
	not_reached: "agentChat.notReached",
};

/** The presses on those choices: a card that just came takes none yet. */
const goesOnPresses = createRequestPresses();

/** The two choices under the line, for the wait `attemptId`, or why the last
 * press did not go through. */
function appendFaultChoice(item: HTMLElement, choices: FaultChoices, hubId: string, attemptId: string): void {
	const state = choices.of(attemptId);
	// Another wait, or another way to it, is another card, also where it reads
	// the same.
	const key = JSON.stringify([hubId, attemptId]);
	item.dataset.request = key;
	goesOnPresses.place([key]);
	const failure = state && CHOICE_FAILED[state];
	if (failure) {
		const problem = element("p", "needs-you__problem", t(failure));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	const choice = (label: string, goOn: boolean, off: boolean) => {
		const button = element("button", `needs-you__action${goOn ? " needs-you__action--primary" : ""}`, label);
		button.type = "button";
		goesOnPresses.wire(button, key, () => off, () => void choices.choose(hubId, attemptId, goOn));
		return button;
	};
	const buttons = element("div", "needs-you__actions");
	buttons.append(
		choice(t("agents.recovery.goOnNow"), true, state !== undefined && !failure),
		choice(t("agents.recovery.leaveStopped"), false, state === "sending" || state === "over"),
	);
	item.append(buttons);
}

/** The card above the box of `talk`, as home lists its agent now, or none. */
export function talkAskCard(app: TalkAskApp, talk: Pick<RecentListRow, "key">): HTMLElement | undefined {
	const list = workNow(app.listing());
	const card = talkAsk(list, talk.key);
	if (!card) {
		const item = talkItem(list, talk.key);
		return item && renderGoesOn(item, Date.now(), app.faultChoices?.());
	}
	return renderTalkAsk(
		card,
		app.answers(),
		{
			open: (source) => app.open(source),
			openTerminal: (source) => app.open(source, "terminal"),
			answerApproval: (asked, choice) => void app.answer(asked, choice),
			answerQuestion: (asked, option) => void app.answer(asked, { option }),
			...(app.answerChat
				? { answerChat: (asked, requestId, answer) => void app.answerChat?.(asked, requestId, answer) }
				: {}),
			...(app.switchAccount ? { switchAccount: app.switchAccount } : {}),
			...(app.modelOffer ? { modelOffer: app.modelOffer } : {}),
			...(app.retryTurn ? { retryTurn: (failed) => void app.retryTurn?.(failed) } : {}),
		},
		app.chatAnswers?.() ?? {},
	);
}
