/**
 * What waits on the person in the Work list (#3089): an agent's approval,
 * answered in its own row, what any other wait says in place of its row's
 * words, and the server keys that wait above the rows.
 *
 * Which agents wait is decided in `homeProjection.needsYou`. An approval is
 * answered through the same request the chat card sends, past the same
 * approval sheet, so its row is a second place to press the button, not a
 * second way to answer. Allow and Deny stand only where the computer carried
 * the request and takes the answer from the phone (`approval_answer`);
 * elsewhere the row says why and opens the terminal (#3078).
 */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import type { UnifiedRow, UnifiedSource } from "./allSessions";
import { needsPersonParts } from "./agentRowText";
import { approvalUnshownLine } from "./approvalUnshown";
import { type ApprovalAnswer, opensChatOnly } from "./chat";
import { element, withMessageLang } from "./dom";
import { type KeyAskCard, keyAskKey, renderKeyAskCard } from "./homeKeyAsk";
import type { HomeKeyAskAnswers } from "./homeKeyAskAnswer";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { createRequestPresses } from "./requestPress";
import type { TextPart } from "./textParts";
import "./workWaits.css";

/** The row's answers, least committal first: Deny, then Allow once. */
const CARD_CHOICES: readonly AgentApprovalChoice[] = ["deny", "approve"];

export interface WaitActions {
	readonly open: (source: UnifiedSource) => void;
	readonly openTerminal?: (source: UnifiedSource) => void;
	/**
	 * Show what the phone knows about a session without attaching: an agent
	 * that exited cannot be opened, so its row leads here.
	 */
	readonly info?: (row: UnifiedRow) => void;
	/** What the button that calls `open` says, where "Open" would not say
	 * what opens: in the agent's own conversation (#3113). */
	readonly openLabel?: string;
	/** Without it an approval's row only opens the agent. */
	readonly answerApproval?: (card: NeedsYouCard, choice: AgentApprovalChoice) => void;
	/** Accept or decline a server key. Without it the card only shows it. */
	readonly answerKey?: (card: KeyAskCard, accept: boolean) => void;
}

/** The server keys that wait on the person, and the answers given to them. */
export interface WaitKeys {
	readonly cards: readonly KeyAskCard[];
	readonly answers: HomeKeyAskAnswers;
}

/** The presses on the list's answers. The list is drawn anew with the rest of
 * home, so they outlive its elements. */
const presses = createRequestPresses();

/** The request or wait a row stands for. A Host counts its attention ids from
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

/**
 * Whether the row still shows its wait: an approval whose answer reached the
 * computer leaves at once, as the chat's card does, and the next catalog read
 * takes the agent out once it moves on.
 */
export function waitShown(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
): boolean {
	return !card.approval || pendingRequestShown(card.approval, answers[needsYouKey(card)]);
}

/** Whether the row opens on its approval: the agent waits on one. */
export function waitsOnApproval(card: NeedsYouCard): boolean {
	return card.status.kind === "approval";
}

/** Tells the presses which answers stand this draw, keys first, so a new
 * answer under the finger holds still a moment (`requestPress.ts`). */
export function placeWaits(cards: readonly NeedsYouCard[], keys: readonly KeyAskCard[]): void {
	presses.place([...keys.map(keyAskKey), ...cards.map(needsYouKey)]);
}

/** The server keys still waiting: an answered one leaves before the
 * computer's next list says so. A key comes before the rows: an agent may be
 * waiting on it. */
export function renderKeyAsks(keys: WaitKeys, answerKey: WaitActions["answerKey"]): HTMLElement[] {
	return shownKeys(keys).map((card) =>
		renderKeyAskCard(card, keys.answers[keyAskKey(card)], answerKey, presses),
	);
}

export function shownKeys(keys: WaitKeys): KeyAskCard[] {
	return keys.cards.filter((card) => keys.answers[keyAskKey(card)]?.state !== "sent");
}

/**
 * What an input wait its computer raised itself waits on, when it did: a
 * dialog in the agent's terminal, or messages its unsent text holds. Either
 * is resolved in that terminal.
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

/** What the row says its agent waits for, where it has no words of its own:
 * an answer, an error, an exit. */
export function waitParts(card: NeedsYouCard): readonly TextPart[] {
	const said = terminalWaitText(card);
	return said === undefined ? needsPersonParts(card.status, card.server) : [{ text: said }];
}

/** An exited agent has no session to attach to: its row shows the session's
 * details, which say where it ran. */
export function waitExited(card: NeedsYouCard): boolean {
	return card.status.kind === "unexpected_exit" || card.status.kind === "sign_in_exit";
}

/**
 * The approval as its row draws it, under the row's `head`: what it asks, all
 * of the request's text, and the answers. Allow and Deny where the computer
 * takes them; elsewhere why not, and Open the terminal.
 */
export function renderApprovalRow(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: WaitActions,
	head: HTMLElement,
): HTMLElement {
	const { row } = card.view;
	const answerApproval = actions.answerApproval;
	const approval = answerApproval ? card.approval : undefined;
	const item = element("li", "needs-you__card work-approval");
	// Not `data-session-id`: that names a list row's button, which focus and
	// tests find by it.
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = needsYouKey(card);
	item.append(head);

	const choices = CARD_CHOICES.filter((choice) => approval?.request.choices.includes(choice));
	// No terminal to open for a chat-owned agent: its chat is where it is
	// answered.
	const chat = opensChatOnly(row.source.session);
	const inTerminal = !chat && choices.length === 0;
	// The head's badge already says it waits for an approval; only a request
	// read in full adds its question.
	if (approval)
		item.append(element("p", "needs-you__ask", t("chat.approval.title", { tool: approval.request.toolName })));
	if (approval?.request.summary)
		item.append(
			withMessageLang(
				element("pre", "needs-you__summary", approval.request.summary),
				approval.request.summary,
			),
		);
	const answer = approval && answers[needsYouKey(card)];
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	if (inTerminal) item.append(element("p", "needs-you__elsewhere", t("chat.approval.inTerminal")));

	const buttons = element("div", "needs-you__actions");
	const terminal = actions.openTerminal ?? actions.open;
	// What the row leaves to the terminal, read on the way to the answers.
	const unshown = approval && approvalUnshownLine(approval.request, () => terminal(row.source));
	if (unshown) buttons.append(unshown);
	const open = element(
		"button",
		inTerminal ? "needs-you__action needs-you__action--primary" : "needs-you__action needs-you__action--aside",
		inTerminal ? t("chat.openTerminal") : (actions.openLabel ?? t("home.needsYou.open")),
	);
	open.type = "button";
	open.addEventListener("click", () => (inTerminal ? terminal : actions.open)(row.source));
	buttons.append(open);
	for (const choice of approval && answerApproval ? choices : []) {
		const button = element(
			"button",
			choice === "approve" ? "needs-you__action needs-you__action--primary" : "needs-you__action",
			t(`home.needsYou.${choice}`),
		);
		button.type = "button";
		presses.wire(
			button,
			needsYouKey(card),
			() => answer?.state === "sending",
			() => answerApproval?.(card, choice),
		);
		buttons.append(button);
	}
	item.append(buttons);
	return item;
}
