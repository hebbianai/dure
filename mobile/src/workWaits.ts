/**
 * What waits on the person in the Work list (#3089): an agent's approval,
 * answered in its own row, what any other wait says in place of its row's
 * words, and the server keys and folders that wait above the rows.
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
import { requestFiles } from "./agentChatFiles";
import {
	canAllowPermission,
	type ChatRequestAnswer,
	hasOptionDescriptions,
	permissionAnswer,
	permissionTitle,
	questionOptionButton,
	singleChoiceAnswer,
} from "./agentChatPending";
import type { AgentChatAnswer } from "./agentChatPendingWire";
import { allowRefusals } from "./allowRefusals";
import type { UnifiedRow, UnifiedSource } from "./allSessions";
import { needsPersonParts } from "./agentRowText";
import { approvalUnshownLine } from "./approvalUnshown";
import { type ApprovalAnswer, opensChatOnly } from "./chat";
import { element, withMessageLang } from "./dom";
import type { HomeAskAnswers } from "./homeAsk";
import { type FolderCard, folderCardKey, renderFolderCard } from "./homeFolderQuestion";
import { type KeyAskCard, keyAskKey, renderKeyAskCard } from "./homeKeyAsk";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { createRequestPresses } from "./requestPress";
import type { TextPart } from "./textParts";
import "./agentChatView.css";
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
	/** Answer a chat-owned agent's permission or single-choice question in place (#2471). */
	readonly answerChat?: (card: NeedsYouCard, requestId: string, answer: AgentChatAnswer) => void;
	/** Accept or decline a server key. Without it the card only shows it. */
	readonly answerKey?: (card: KeyAskCard, accept: boolean) => void;
	/** Trust a folder or end the start that waits for it. As for a key. */
	readonly answerFolder?: (card: FolderCard, trust: boolean) => void;
}

/** Cards that wait on the person, and the answers given to them. */
interface Asked<Card> {
	readonly cards: readonly Card[];
	readonly answers: HomeAskAnswers;
}

/** What the computers themselves ask: server keys, and the folders agents wait
 * to start in. */
export interface ComputerAsks {
	readonly keys: Asked<KeyAskCard>;
	readonly folders: Asked<FolderCard>;
}

/** The presses on the list's answers. The list is drawn anew with the rest of
 * home, so they outlive its elements. */
const presses = createRequestPresses();

/** The request or wait a row stands for. A Host counts its attention ids from
 * the start of each terminal, so one alone names no request. */
export function rowRequestKey(
	row: Pick<UnifiedRow, "source" | "sessionId">,
	requestId: string | undefined,
): string {
	const { source } = row;
	return JSON.stringify([
		source.kind === "hub" ? source.hubId : source.serverId,
		row.sessionId,
		source.session.terminal_epoch,
		requestId,
	]);
}

export function needsYouKey({ view: { row }, approval, chatRequest }: NeedsYouCard): string {
	return rowRequestKey(row, approval?.attentionId ?? chatRequest?.pending.request_id);
}

/**
 * Whether the row still shows its wait: an approval or chat request whose
 * answer reached the computer leaves at once, as the chat's card does, and the
 * next catalog read takes the agent out once it moves on.
 */
export function waitShown(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>> = {},
): boolean {
	const key = needsYouKey(card);
	if (card.approval) return pendingRequestShown(card.approval, answers[key]);
	if (card.chatRequest) {
		const answer = chatAnswers[key];
		return !(answer?.requestId === card.chatRequest.pending.request_id && answer.state === "sent");
	}
	return true;
}

/** Whether the row opens on its approval: the agent waits on one. */
export function waitsOnApproval(card: NeedsYouCard): boolean {
	return card.status.kind === "approval";
}

/** Whether the row renders an inline request card on Home / Work: an approval
 * wait, or a chat-owned agent's single-choice question (#2471). */
export function waitsInline(card: NeedsYouCard): boolean {
	return waitsOnApproval(card) || card.chatRequest?.kind === "question";
}

/** Tells the presses which answers stand this draw, the computers' asks first, so a new
 * answer under the finger holds still a moment (`requestPress.ts`). */
export function placeWaits(cards: readonly NeedsYouCard[], { keys, folders }: ComputerAsks): void {
	presses.place([
		...waiting(keys, keyAskKey).map(keyAskKey),
		...waiting(folders, folderCardKey).map(folderCardKey),
		...cards.map(needsYouKey),
	]);
}

/** The cards still waiting: an answered one leaves before the computer's next
 * list says so. */
function waiting<Card>({ cards, answers }: Asked<Card>, key: (card: Card) => string): Card[] {
	return cards.filter((card) => answers[key(card)]?.state !== "sent");
}

/** What the computers ask comes before the rows: an agent may be waiting on
 * it. */
export function renderComputerAsks(
	{ keys, folders }: ComputerAsks,
	actions: Pick<WaitActions, "answerKey" | "answerFolder">,
): HTMLElement[] {
	return [
		...waiting(keys, keyAskKey).map((card) =>
			renderKeyAskCard(card, keys.answers[keyAskKey(card)], actions.answerKey, presses),
		),
		...waiting(folders, folderCardKey).map((card) =>
			renderFolderCard(card, folders.answers[folderCardKey(card)], actions.answerFolder, presses),
		),
	];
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
 * Tapping anywhere on a Needs you card outside its own interactive controls
 * opens that agent's conversation, never triggering an answer button (#3573).
 */
export function wireCardOpen(item: HTMLElement, open: () => void): void {
	item.classList.add("needs-you__card--openable");
	item.addEventListener("click", (event) => {
		const target = event.target;
		if (target instanceof Element && target.closest("button, a, input, textarea, select, [role='button']")) {
			return;
		}
		// The tap that ends selecting the card's own words opens nothing.
		const selection = window.getSelection();
		if (selection && !selection.isCollapsed && selection.containsNode(item, true)) return;
		open();
	});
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
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>> = {},
): HTMLElement {
	if (card.chatRequest?.kind === "permission") {
		return renderChatPermissionRow(card, card.chatRequest, chatAnswers, actions, head);
	}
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
	const terminal = actions.openTerminal ?? actions.open;
	const openCard = () => (inTerminal ? terminal : actions.open)(row.source);
	wireCardOpen(item, openCard);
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
	// What the row leaves to the terminal, read on the way to the answers.
	const unshown = approval && approvalUnshownLine(approval.request, () => terminal(row.source));
	if (unshown) buttons.append(unshown);
	const open = element(
		"button",
		inTerminal ? "needs-you__action needs-you__action--primary" : "needs-you__action needs-you__action--aside",
		inTerminal ? t("chat.openTerminal") : (actions.openLabel ?? t("home.needsYou.open")),
	);
	open.type = "button";
	open.addEventListener("click", openCard);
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

function renderChatPermissionRow(
	card: NeedsYouCard,
	request: Extract<NonNullable<NeedsYouCard["chatRequest"]>, { kind: "permission" }>,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>>,
	actions: WaitActions,
	head: HTMLElement,
): HTMLElement {
	const { row } = card.view;
	const { pending, rules } = request;
	const key = needsYouKey(card);
	const answer = chatAnswers[key];
	const answerChat = actions.answerChat;
	const refusal =
		row.source.kind === "hub"
			? allowRefusals({
					hubId: row.source.hubId,
					agentId: row.source.session.session_id,
					terminalEpoch: row.source.session.terminal_epoch,
				}).of(pending.request_id)
			: undefined;
	const allowOffered = canAllowPermission(rules, refusal !== undefined);
	const item = element("li", "needs-you__card work-approval");
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = key;
	const openCard = () => actions.open(row.source);
	wireCardOpen(item, openCard);
	item.append(head);

	const files = requestFiles(pending);
	item.append(element("p", "needs-you__ask", permissionTitle(rules, files.length > 0)), ...files);
	if (rules.summary) {
		item.append(withMessageLang(element("pre", "needs-you__summary", rules.summary), rules.summary));
	}
	if (!rules.allowable) {
		item.append(element("p", "needs-you__elsewhere", t("agentChat.permission.hint")));
	}
	// Why Allow is gone stays, also when a later Deny fails for its own reason.
	const later = answer?.problem?.key === refusal?.key ? undefined : answer?.problem;
	for (const notice of [refusal, later]) {
		if (!notice) continue;
		const problem = element("p", "needs-you__problem", t(notice.key, notice.values));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}

	const buttons = element("div", "needs-you__actions");
	const open = element(
		"button",
		answerChat ? "needs-you__action needs-you__action--aside" : "needs-you__action needs-you__action--primary",
		actions.openLabel ?? t("home.needsYou.open"),
	);
	open.type = "button";
	open.addEventListener("click", openCard);
	buttons.append(open);
	if (answerChat) {
		const choose = (allow: boolean, className: string, label: string) => {
			const button = element("button", className, label);
			button.type = "button";
			presses.wire(
				button,
				key,
				() => answer?.state === "sending",
				() => answerChat(card, pending.request_id, permissionAnswer(rules, allow)),
			);
			buttons.append(button);
		};
		choose(false, "needs-you__action", t("agentChat.permission.deny"));
		if (allowOffered && rules.allowLabel) {
			choose(true, "needs-you__action needs-you__action--primary", t(rules.allowLabel));
		}
	}
	item.append(buttons);
	return item;
}

/** A chat-owned agent's single-choice question answered in its row (#2471). */
export function renderChatQuestionRow(
	card: NeedsYouCard,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>>,
	actions: WaitActions,
	head: HTMLElement,
): HTMLElement {
	const request = card.chatRequest;
	if (request?.kind !== "question") return renderApprovalRow(card, {}, actions, head, chatAnswers);
	const { row } = card.view;
	const { pending, question } = request;
	const key = needsYouKey(card);
	const answer = chatAnswers[key];
	const answerChat = actions.answerChat;
	const item = element("li", "needs-you__card work-approval work-question");
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = key;
	const openCard = () => actions.open(row.source);
	wireCardOpen(item, openCard);
	item.append(head);

	const header = question.header?.trim();
	if (header) item.append(withMessageLang(element("p", "needs-you__header", header), header));
	item.append(withMessageLang(element("p", "needs-you__ask", question.question), question.question));
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem.key, answer.problem.values));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}

	const described = hasOptionDescriptions(question.options);
	const options = element(
		"div",
		described ? "needs-you__options needs-you__options--described" : "needs-you__options",
	);
	options.setAttribute("role", "group");
	options.setAttribute("aria-label", t("team.question.options"));
	question.options.forEach((option, index) => {
		const button = questionOptionButton(option, "needs-you");
		const payload = singleChoiceAnswer(question, index);
		if (answerChat && payload) {
			presses.wire(
				button,
				key,
				() => answer?.state === "sending",
				() => answerChat(card, pending.request_id, payload),
			);
		} else {
			button.disabled = true;
		}
		options.append(button);
	});
	item.append(options);

	const buttons = element("div", "needs-you__actions");
	const open = element(
		"button",
		answerChat ? "needs-you__action needs-you__action--aside" : "needs-you__action needs-you__action--primary",
		actions.openLabel ?? t("home.needsYou.open"),
	);
	open.type = "button";
	open.addEventListener("click", openCard);
	buttons.append(open);
	item.append(buttons);
	return item;
}
