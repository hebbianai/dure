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
 * computer takes them from the phone (`goesOn.ts`).
 */

import { providerShutdown } from "@/lib/agents/providerCatalog";
import { type RecentListRow, recentKey } from "@/lib/team/recentConversations";
import { newActionId } from "./actionId";
import type { ChatRequestAnswer } from "./agentChatPending";
import type { AgentChatAnswer } from "./agentChatPendingWire";
import type { UnifiedSource } from "./allSessions";
import { type ApprovalAnswer, opensChatOnly, resumableAgentId } from "./chat";
import { element } from "./dom";
import type { HomeAnswer } from "./homeApprovalAnswer";
import type { FaultChoices } from "./faultChoices";
import { choiceButtons, goesOn } from "./goesOn";
import { goesOnAfterFault, homeRowDisplayState, markedAgentId, type NeedsYouCard } from "./homeProjection";
import { accountId } from "./hostAccounts";
import { currentLanguage, t } from "./i18n";
import { createRequestPresses, type RequestPresses } from "./requestPress";
import { resumeProblemText, resumeSessionOnly } from "./sessionResume";
import { drawParts } from "./textParts";
import type { GoOnFailure, GoOnIds, UnfinishedChoices } from "./unfinishedChoices";
import { renderUnfinishedCard } from "./unfinishedNotice";
import { projectWork, type WorkItem, type WorkList, workItems, workRowState } from "./workList";
import {
	needsYouKey,
	pressKey,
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
	/** Dismissals and Go on state for unfinished agents (#4859). */
	readonly unfinishedChoices?: () => UnfinishedChoices | undefined;
	/** Refreshes the computer listings (used after resuming a stopped agent before Go on). */
	readonly refreshHubs?: () => Promise<void>;
	/** Surfaces a problem that occurs after a conversation bar unmounts. */
	readonly notifyProblem?: (message: string) => void;
}

/** Whether the agent asks the person something its conversation shows: an
 * approval, or an answer it waits for. An exit stays on its row and its
 * agent's screen. */
function asksInTalk(card: NeedsYouCard): boolean {
	return card.status.kind === "approval" || card.status.kind === "input";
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

/** The agent of the conversation `talkKey` as home lists it. */
export const talkAgentRow = (listing: WorkListing, talkKey: string): WorkItem["view"] =>
	talkItem(workNow(listing), talkKey)?.view;

/** What the agent of the conversation `talkKey` asks there, or that its last
 * turn failed, or nothing. */
export function talkAsk(list: WorkList, talkKey: string): NeedsYouCard | undefined {
	const item = talkItem(list, talkKey);
	if (!item) return undefined;
	return asked(item) ?? (item.card?.status.kind === "error" && !item.card.turnRunning ? item.card : undefined);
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
	placed?: RequestPresses,
): HTMLElement | undefined {
	const { source } = card.view.row;
	const terminal = opensChatOnly(source.session) ? undefined : actions.openTerminal;
	const opens: WaitActions = terminal ? { ...actions, open: terminal, openLabel: t("chat.openTerminal") } : actions;
	if (card.status.kind === "error") {
		if (!waitShown(card, answers, chatAnswers)) return undefined;
		return renderFailureRow(card, terminal ? opens : { ...actions, openLabel: t("talk.openChat") }, chatAnswers, placed);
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

/** The presses on the card of an agent that goes on by itself: one that just
 * came takes none yet. */
const goesOnPresses = createRequestPresses();

/** The line of an agent that goes on by itself after a fault that passes, with
 * the two choices or why the last press did not go through. */
function renderGoesOn({ view }: WorkItem, now: number, choices: FaultChoices | undefined): HTMLElement | undefined {
	const wait = view && goesOnAfterFault(view, now);
	if (!wait) return undefined;
	const { source } = view.row;
	// Another way to the same agent may lead the row.
	const named = source.kind === "hub" && source.session.presentation?.recoveryFault?.attemptId === wait.attemptId;
	const { words, choice } = goesOn(wait, now, named ? source.hubId : undefined, choices);
	const line = element("p", undefined, words);
	line.setAttribute("role", "status");
	const item = element("li", "needs-you__card talk-ask talk-ask--goes-on");
	item.append(line);
	if (!choice) return item;
	item.dataset.request = choice.key;
	if (choice.problem) {
		const problem = element("p", "needs-you__problem", choice.problem);
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	const buttons = element("div", "needs-you__actions");
	buttons.append(...choiceButtons(choice, goesOnPresses, (goOn) => `needs-you__action${goOn ? " needs-you__action--primary" : ""}`));
	item.append(buttons);
	return item;
}

/** The card of an agent that goes on by itself after its limit's reset, while it
 * can go on with another model now or that change waits (#4621). It asks the
 * person nothing, so the Work list holds no card of it. */
function offeredWhileWaiting({ view }: WorkItem, actions: Pick<TalkAskApp, "modelOffer">): NeedsYouCard | undefined {
	if (!view?.row.source.reachable || view.recoveryFault || view.continuesAtMs === undefined) return undefined;
	if (homeRowDisplayState(view) !== "waiting") return undefined;
	const card: NeedsYouCard = { view, status: { kind: "error" } };
	return view.modelChangeWaits || actions.modelOffer?.(card) ? card : undefined;
}

/** The line of an agent that changed its model after a limit and wasn't told to
 * go on (#4621): the box below it is where the person tells it. */
function renderUntold({ view }: WorkItem): HTMLElement | undefined {
	if (!view?.goOnUntold) return undefined;
	const line = element("p", undefined, t("talk.goOnUntold"));
	line.setAttribute("role", "status");
	const item = element("li", "needs-you__card talk-ask talk-ask--goes-on talk-ask--untold");
	item.append(line);
	return item;
}

/** The presses on the unfinished bar: a newly appearing bar holds still briefly. */
const unfinishedPresses = createRequestPresses();

/** Callback for posting a message directly into the open Talk conversation. */
type TalkPost = (
	body: string,
	clientId: string,
) => Promise<{ readonly why: string; readonly unsure: boolean } | undefined>;

/** The quiet unfinished-agent bar above a Talk conversation's box (#4859). */
function renderTalkUnfinished(
	item: WorkItem,
	app: TalkAskApp,
	post?: TalkPost,
): HTMLElement | undefined {
	const entry = item.unfinished;
	const view = item.view;
	if (!entry || !view?.row.source.reachable) return undefined;
	const { source } = view.row;
	const hubId = view.listedBy?.hubId ?? (source.kind === "hub" ? source.hubId : undefined);
	const agentId = markedAgentId(view);
	const choices = app.unfinishedChoices?.();
	if (hubId && agentId && choices?.isDismissed(hubId, agentId, entry.episode)) {
		return undefined;
	}
	const requestKey = JSON.stringify([hubId ?? item.key, agentId ?? view.row.sessionId, entry.episode]);
	const providerId = source.kind === "hub" ? source.session.provider_id : view.provider;
	const shutdown = providerId ? providerShutdown(providerId, currentLanguage()) : undefined;
	const needsResume =
		source.kind === "hub" &&
		!source.session.agent_chat &&
		view.restingSinceMs === undefined &&
		workRowState(view) === "exited";
	const canGoOn =
		post !== undefined &&
		!shutdown &&
		(!needsResume ||
			(source.kind === "hub" && resumableAgentId(source.session) !== undefined));

	const onDismiss =
		entry.dismissable && choices && hubId && agentId
			? () => void choices.dismiss(hubId, agentId, entry.episode)
			: undefined;

	const onGoOn = canGoOn
		? () => {
				const run = async ({ resumeId, postId }: GoOnIds): Promise<GoOnFailure | undefined> => {
					if (needsResume && source.kind === "hub" && agentId) {
						const resumed = await resumeSessionOnly(
							{ id: source.hubId, boxId: source.session.box_id },
							source.session,
							agentId,
							resumeId,
						);
						if ("problem" in resumed) {
							if (resumed.problem === "refused") void app.refreshHubs?.().catch(() => {});
							return {
								failed: resumeProblemText(resumed.problem),
								clearResumeId: !resumed.lost,
							};
						}
						if (resumed.outcome === "removed") {
							void app.refreshHubs?.().catch(() => {});
							return {
								failed: t("agentChat.refused.agentNotFound"),
								clearResumeId: true,
							};
						}
						void app.refreshHubs?.().catch(() => {});
					}
					const result = await post(t("agents.chat.recovery.goOnMessage"), postId);
					if (result) {
						if (needsResume) app.notifyProblem?.(result.why);
						return {
							failed: result.why,
							clearPostId: result.unsure ? false : "if_not_unsure",
							postUnsure: result.unsure,
						};
					}
					return undefined;
				};
				if (choices) {
					void choices.runGoOn(requestKey, run);
				} else {
					void run({ resumeId: newActionId(), postId: newActionId() });
				}
			}
		: undefined;

	return renderUnfinishedCard({
		entry,
		requestKey,
		presses: unfinishedPresses,
		dismissState: hubId && agentId ? choices?.dismissState(hubId, agentId, entry.episode) : undefined,
		onDismiss,
		goOnState: choices?.goOnState(requestKey),
		onGoOn,
	});
}

/** The card above the box of `talk`, as home lists its agent now, or none. */
export function talkAskCard(
	app: TalkAskApp,
	talk: Pick<RecentListRow, "key">,
	post?: TalkPost,
): HTMLElement | undefined {
	const list = workNow(app.listing());
	const item = talkItem(list, talk.key);
	const asks = talkAsk(list, talk.key);
	const waiting = asks || !item ? undefined : offeredWhileWaiting(item, app);
	const card = asks ?? waiting;
	if (!card) {
		return (
			item &&
			(renderGoesOn(item, Date.now(), app.faultChoices?.()) ??
				renderUntold(item) ??
				renderTalkUnfinished(item, app, post))
		);
	}
	if (waiting) goesOnPresses.place([pressKey(waiting)]);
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
		waiting && goesOnPresses,
	);
}
