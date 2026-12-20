/**
 * Home's Needs you section: every agent only a person can move forward — an
 * approval, an answer, an error or an unexpected exit — above the list, with
 * the approval answered in place.
 *
 * What waits is decided in `homeProjection.needsYou`; this file only draws it.
 * The answers go through the same approval request the chat card sends, past
 * the same approval sheet, so a card is a second place to press the button,
 * not a second way to answer.
 */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import type { UnifiedRow, UnifiedSource } from "./allSessions";
import { needsPersonParts } from "./agentRowText";
import { approvalUnshownLine } from "./approvalUnshown";
import type { ApprovalAnswer } from "./chat";
import { element, withMessageLang } from "./dom";
import { homeCardHead, homeCardSection } from "./homeCard";
import { type KeyAskCard, keyAskKey, renderKeyAskCard } from "./homeKeyAsk";
import type { HomeKeyAskAnswers } from "./homeKeyAskAnswer";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { createRequestPresses } from "./requestPress";
import "./homeNeedsYou.css";
import { drawParts } from "./textParts";

/** The card's answers, least committal first: Deny, then Allow once. */
const CARD_CHOICES: readonly AgentApprovalChoice[] = ["deny", "approve"];

export interface NeedsYouActions {
	readonly open: (source: UnifiedSource) => void;
	readonly openTerminal?: (source: UnifiedSource) => void;
	/**
	 * Show what the phone knows about a session without attaching: an agent
	 * that exited cannot be opened, so its card leads here. Without it the
	 * card only says why.
	 */
	readonly info?: (row: UnifiedRow) => void;
	/** Without it the card only opens the agent. */
	readonly answerApproval?: (
		card: NeedsYouCard,
		choice: AgentApprovalChoice,
	) => void;
	/** Accept or decline a server key. Without it the card only shows it. */
	readonly answerKey?: (card: KeyAskCard, accept: boolean) => void;
}

/** The server keys that wait on the person, and the answers given to them. */
export interface NeedsYouKeys {
	readonly cards: readonly KeyAskCard[];
	readonly answers: HomeKeyAskAnswers;
}

const NO_KEYS: NeedsYouKeys = { cards: [], answers: {} };

/**
 * The cards still waiting on this phone: an approval whose answer reached the
 * computer leaves at once, as the chat's card does, and the next catalog read
 * takes the agent out once it moves on.
 */
function shownNeedsYou(
	cards: readonly NeedsYouCard[],
	answers: Readonly<Record<string, ApprovalAnswer>>,
): NeedsYouCard[] {
	return cards.filter(
		(card) =>
			!card.approval ||
			pendingRequestShown(card.approval, answers[needsYouKey(card)]),
	);
}

/** The presses on the section's cards. It is drawn anew with the rest of home,
 * so they outlive its elements. */
const presses = createRequestPresses();

/** The request or wait a card stands for. A Host counts its attention ids from
 * the start of each terminal, so one alone names no request. */
export function needsYouKey({ view: { row }, approval }: NeedsYouCard): string {
	const { source } = row;
	return JSON.stringify([
		source.kind === "hub" ? source.hubId : source.serverId,
		row.sessionId,
		source.session.terminal_epoch,
		approval?.attentionId,
	]);
}

/** The section, or nothing when no agent and no server key waits. A server
 * key comes first: an agent may be waiting on it. */
export function renderNeedsYou(
	cards: readonly NeedsYouCard[],
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: NeedsYouActions,
	keys: NeedsYouKeys = NO_KEYS,
): HTMLElement | undefined {
	const shown = shownNeedsYou(cards, answers);
	// An answered key leaves before the computer's next list says so.
	const keyCards = keys.cards.filter(
		(card) => keys.answers[keyAskKey(card)]?.state !== "sent",
	);
	presses.place([...keyCards.map(keyAskKey), ...shown.map(needsYouKey)]);
	if (shown.length + keyCards.length === 0) return undefined;
	return homeCardSection("needs-you", t("home.needsYou.title"), [
		...keyCards.map((card) =>
			renderKeyAskCard(card, keys.answers[keyAskKey(card)], actions.answerKey, presses),
		),
		...shown.map((card) => renderCard(card, answers, actions)),
	]);
}

/**
 * What an input wait its computer raised itself waits on, when it did: a
 * dialog in the agent's terminal, or messages its unsent text holds. Either
 * is resolved in that terminal, so the card opens it instead of a reply.
 */
function terminalWaitText(card: NeedsYouCard): string | undefined {
	if (card.status.kind !== "input") return undefined;
	const { terminalDialog, heldPrompts } = card.view;
	if (terminalDialog) return t("home.needsYou.dialog");
	if (heldPrompts === undefined) return undefined;
	return heldPrompts === 1
		? t("home.needsYou.heldPrompts.one")
		: t("home.needsYou.heldPrompts.other", { n: heldPrompts });
}

/**
 * The way from the card to the agent. A running agent opens, on Reply for a
 * question, and on its terminal for an approval that is answered there. An
 * agent that exited has no session to attach to, so its card shows the
 * session's details, which say where it ran.
 */
function cardAction(
	card: NeedsYouCard,
	actions: NeedsYouActions,
	answeredInTerminal: boolean,
): HTMLButtonElement | undefined {
	const row = card.view.row;
	const { info } = actions;
	const open = (answeredInTerminal && actions.openTerminal) || actions.open;
	const exited =
		card.status.kind === "unexpected_exit" ||
		card.status.kind === "sign_in_exit";
	const run = exited
		? info && (() => info(row))
		: () => open(row.source);
	if (!run) return undefined;
	const button = element(
		"button",
		"needs-you__action",
		exited
			? t("sessionInfo.action")
			: answeredInTerminal
				? t("chat.openTerminal")
				: card.status.kind === "input" && !terminalWaitText(card)
					? t("home.needsYou.reply")
					: t("home.needsYou.open"),
	);
	button.type = "button";
	button.addEventListener("click", run);
	return button;
}

function renderCard(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: NeedsYouActions,
): HTMLElement {
	const { view } = card;
	const answerApproval = actions.answerApproval;
	const approval = answerApproval ? card.approval : undefined;
	const row = view.row;
	const item = element("li", "needs-you__card");
	// Not `data-session-id`: that names the list row's button, which focus and
	// tests find by it.
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = needsYouKey(card);

	item.append(homeCardHead(view));

	const ask = element("p", "needs-you__ask");
	const said = approval
		? t("chat.approval.title", { tool: approval.request.toolName })
		: terminalWaitText(card);
	if (said !== undefined) ask.textContent = said;
	else
		ask.append(
			...drawParts(needsPersonParts(card.status, card.server)),
		);
	const choices = CARD_CHOICES.filter((choice) =>
		approval?.request.choices.includes(choice),
	);
	const answeredInTerminal = approval !== undefined && choices.length === 0;
	const open = cardAction(card, actions, answeredInTerminal);

	// A card the person answers elsewhere is one line: what it waits for, and
	// the way to the agent. Many waiting agents must not push the list away.
	if (!approval || !answerApproval || !open) {
		const line = element("div", "needs-you__line");
		line.append(ask);
		if (open) line.append(open);
		item.append(line);
		return item;
	}

	item.append(ask);
	if (approval.request.summary)
		item.append(
			withMessageLang(
				element("pre", "needs-you__summary", approval.request.summary),
				approval.request.summary,
			),
		);
	// Why the agent asks, as its terminal says under the request.
	if (approval.request.reason)
		item.append(
			withMessageLang(
				element("p", "needs-you__reason", approval.request.reason),
				approval.request.reason,
			),
		);
	const answer = answers[needsYouKey(card)];
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	if (answeredInTerminal)
		item.append(
			element("p", "needs-you__elsewhere", t("chat.approval.inTerminal")),
		);
	const buttons = element("div", "needs-you__actions");
	// What the card leaves to the terminal, read on the way to the answers.
	const unshown = approvalUnshownLine(approval.request, () =>
		(actions.openTerminal ?? actions.open)(row.source),
	);
	if (unshown) buttons.append(unshown);
	open.classList.add(
		answeredInTerminal
			? "needs-you__action--primary"
			: "needs-you__action--aside",
	);
	buttons.append(open);
	for (const choice of choices) {
		const button = element(
			"button",
			choice === "approve"
				? "needs-you__action needs-you__action--primary"
				: "needs-you__action",
			t(`home.needsYou.${choice}`),
		);
		button.type = "button";
		presses.wire(
			button,
			needsYouKey(card),
			() => answer?.state === "sending",
			() => answerApproval(card, choice),
		);
		buttons.append(button);
	}
	item.append(buttons);
	return item;
}
