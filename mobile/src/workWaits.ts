/**
 * What waits on the person in the Work list (#3089): an agent's approval or
 * one-choice question, answered in its own row, what any other wait says in
 * place of its row's words, and the server keys and folders that wait above the
 * rows.
 *
 * Which agents wait is decided in `homeProjection.openRequests`. An approval is
 * answered through the same request the chat card sends, past the same
 * approval sheet, so its row is a second place to press the button, not a
 * second way to answer. Allow and Deny stand only where the computer carried
 * the request and takes the answer from the phone (`approval_answer`);
 * elsewhere the row says why and opens the terminal (#3078).
 */

import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { resumeOption } from "@/lib/agents/inputReason";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { answerableQuestion } from "@/lib/agents/questionRequest";
import { modelWaitKeys } from "@/lib/agents/chat/modelChangeWait";
import type { HubModelChangeWait, HubModelOffer } from "@/lib/hub/agentSettingWire";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import { canSwitchAccount, standingFailureCopy } from "./agentChat";
import { openedDiffs } from "./agentChatFiles";
import {
	addPermissionAnswers,
	canRetry,
	type ChatRequestAnswer,
	hasOptionDescriptions,
	permissionTitle,
	questionOptionButton,
	singleChoiceAnswer,
} from "./agentChatPending";
import type { AgentChatAnswer } from "./agentChatPendingWire";
import { allowRefusals } from "./allowRefusals";
import { sessionOrigin, type UnifiedRow, type UnifiedSource } from "./allSessions";
import { continuesAfterResetText, failureRowText, limitResetsText, needsPersonParts } from "./agentRowText";
import { approvalUnshownLine } from "./approvalUnshown";
import { type ApprovalAnswer, opensChatOnly } from "./chat";
import { element, withMessageLang } from "./dom";
import type { HomeAskAnswers } from "./homeAsk";
import { type FolderCard, folderCardKey, renderFolderCard } from "./homeFolderQuestion";
import { type KeyAskCard, keyAskKey, renderKeyAskCard } from "./homeKeyAsk";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import type { ModelOfferPress } from "./modelOfferPresses";
import { createRequestPresses, type RequestPresses } from "./requestPress";
import { drawParts, partsAround, type TextPart } from "./textParts";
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
	/** Pick an option, by its label, of a terminal agent's question (#2011). */
	readonly answerQuestion?: (card: NeedsYouCard, option: string) => void;
	/** Answer a chat-owned agent's permission or single-choice question in place (#2471). */
	readonly answerChat?: (card: NeedsYouCard, requestId: string, answer: AgentChatAnswer) => void;
	/** Send the message of a chat-owned agent's failed turn once more (#4290). */
	readonly retryTurn?: (card: NeedsYouCard) => void;
	/** Opens the account switch of the agent, where a computer offers one. */
	readonly switchAccount?: (card: NeedsYouCard) => (() => void) | undefined;
	/** The model a computer offers the agent to go on with, and its press (#4621). */
	readonly modelOffer?: (card: NeedsYouCard) => ModelOfferPress | undefined;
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
const diffs = openedDiffs();
/** Unsent checks shared by Work and Talk, only for the lifetime of each menu. */
const checkedResumes = new Set<string>();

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

export function requestIdOf({ approval, question, resumeChoice, chatRequest, failure }: NeedsYouCard): string | undefined {
	const failed = failure ? `failure:${failure.sequence}` : undefined;
	return (approval ?? question ?? resumeChoice)?.attentionId ?? chatRequest?.pending.request_id ?? failed;
}

export function needsYouKey(card: NeedsYouCard): string {
	return rowRequestKey(card.view.row, requestIdOf(card));
}

/** What a press on the card is for: another offer of a model is another press,
 * also where the card stays (#4621). */
export function pressKey(card: NeedsYouCard): string {
	if (card.resumeChoice) return JSON.stringify([needsYouKey(card), card.resumeChoice.choices, card.resumeChoice.remember]);
	const offer = card.view.goOnWithModel;
	return offer ? JSON.stringify([needsYouKey(card), offer.stop, offer.model]) : needsYouKey(card);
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
	const pending = card.approval ?? card.question ?? card.resumeChoice;
	if (pending) return pendingRequestShown(pending, answers[key]);
	if (card.chatRequest) {
		const answer = chatAnswers[key];
		return !(answer?.requestId === card.chatRequest.pending.request_id && answer.state === "sent");
	}
	// Its message went again or a new turn is already running.
	if (card.turnRunning) return false;
	return !(card.failure && chatAnswers[key]?.state === "sent");
}

/** Whether the row opens on its approval: the agent waits on one. */
export function waitsOnApproval(card: NeedsYouCard): boolean {
	return card.status.kind === "approval";
}

/** Whether the row renders an inline request card on Home / Work: an approval
 * wait, or a single-choice question of a terminal agent (#2011) or of a
 * chat-owned one (#2471). */
export function waitsInline(card: NeedsYouCard): boolean {
	return waitsOnApproval(card) || card.resumeChoice !== undefined || card.question !== undefined || card.chatRequest?.kind === "question";
}

/** Tells the presses which answers stand this draw, the computers' asks first, so a new
 * answer under the finger holds still a moment (`requestPress.ts`). What waits on a
 * lead has its card in Talk alone: its opened changes stay, but it is new on
 * this list once it waits on the person. */
export function placeWaits(
	cards: readonly NeedsYouCard[],
	{ keys, folders }: ComputerAsks,
	leadsCards: readonly NeedsYouCard[] = [],
): void {
	const waitingCards = [...cards, ...leadsCards];
	diffs.keep(waitingCards.map(needsYouKey));
	for (const key of checkedResumes) {
		if (!waitingCards.some((card) => card.resumeChoice?.remember && needsYouKey(card) === key)) checkedResumes.delete(key);
	}
	presses.place([
		...waiting(keys, keyAskKey).map(keyAskKey),
		...waiting(folders, folderCardKey).map(folderCardKey),
		...cards.map(pressKey),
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

/** Whether a usage or rate limit stopped the agent in error (#4724): its
 * timeline's own reason decides where there is one. Otherwise its computer says
 * so, and one that doesn't yet still says when the limit resets, while that is
 * ahead (#4708). */
export function stoppedAtLimit({ status, failure, view }: NeedsYouCard, nowMs = Date.now()): boolean {
	if (failure) return failure.atLimit === true;
	if (status.kind !== "error") return false;
	if (view.displayState === "limit" || view.turnFailure?.atLimit) return true;
	return view.limitResetsAtMs !== undefined && view.limitResetsAtMs > nowMs;
}

/** What the row says its agent waits for, where it has no words of its own:
 * an answer, an error, a limit, an exit. */
export function waitParts(card: NeedsYouCard): readonly TextPart[] {
	if (card.resumeChoice) return partsAround("home.resumeChoice.question", "provider", PROVIDERS.claude.label);
	const said = terminalWaitText(card);
	if (said !== undefined) return [{ text: said }];
	if (card.status.kind === "error") {
		return [{ text: failureRowText(card.view.turnFailure, stoppedAtLimit(card)) }];
	}
	return needsPersonParts(card.status, card.server);
}

/** What stopped an agent in error, in its own chat's sentences: Dure's own
 * second sentence too, such as a cloud's, and never a provider's raw words,
 * which that chat shows. Where a computer offers a model, its group's sentence
 * comes first, and where that change waits, for what and who tells the agent
 * then comes last (#4621). The catalog supplies the reason before the chat
 * arrives and for agents that have only a terminal. */
function failureSentences(
	card: NeedsYouCard,
	offered: HubModelOffer | undefined,
	waits: HubModelChangeWait | undefined,
): readonly string[] {
	const { view } = card;
	const failure = card.failure ?? view.turnFailure;
	const atLimit = stoppedAtLimit(card);
	const group = (offered ?? waits)?.group;
	const resets = group !== undefined || atLimit ? (continuesAfterResetText(view.continuesAtMs) ?? limitResetsText(view.limitResetsAtMs)) : undefined;
	if (group !== undefined) {
		const [until, then] = waits ? modelWaitKeys(waits.after, waits.told === true) : [];
		return [
			t("agents.chat.turnFailure.groupLimit", { model: group }),
			...(resets ? [resets] : []),
			...(waits && until && then ? [`${t(until, { model: waits.name })} ${t(then)}`] : []),
		];
	}
	if (resets && !failure?.atLimit) {
		return [t(presentTurnFailure("usage_limit").copy), resets];
	}
	if (failure) {
		const { detail } = failure;
		return [
			t(standingFailureCopy(failure)),
			...(resets ? [resets] : []),
			...(detail && typeof detail !== "string" ? [t(detail.key, detail.vars)] : []),
		];
	}
	if (atLimit) {
		return resets ? [t(presentTurnFailure("usage_limit").copy), resets] : [t(AGENT_STATUS_MARK.limit.labelKey)];
	}
	return [t("agents.chat.lifecycle.turn_failed")];
}

/**
 * The failed turn of an agent, above the box of its conversation: why, and
 * the way on. Its message is sent again where its chat offers that, and one a
 * limit stopped goes on with another account (#4493), in the colour of what
 * waits for the person unless it goes on by itself; anything else is done where the agent opens. Where its
 * computer offers a model that has room, that comes first and the account
 * second (#4621).
 */
export function renderFailureRow(
	card: NeedsYouCard,
	actions: WaitActions,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>> = {},
	/** The presses that place this card, where the list doesn't. */
	placed: RequestPresses = presses,
): HTMLElement {
	const key = needsYouKey(card);
	const answer = chatAnswers[key];
	const press = actions.modelOffer?.(card);
	const offered = press && card.view.goOnWithModel;
	const waits = offered ? undefined : card.view.modelChangeWaits;
	const atLimit = offered !== undefined || waits !== undefined || stoppedAtLimit(card);
	// One that goes on by itself only gets an offer: it doesn't stand still for the person.
	const failure = card.failure ?? card.view.turnFailure;
	const look = card.view.continuesAtMs !== undefined ? "goes-on" : atLimit ? "limit" : failure?.unconfirmed ? "unconfirmed" : "failed";
	const item = element("li", `needs-you__card talk-ask talk-ask--${look}`);
	item.dataset.request = key;
	const openCard = () => actions.open(card.view.row.source);
	wireCardOpen(item, openCard);
	const [reason, ...more] = failureSentences(card, offered, waits);
	const why = element("div", "talk-ask__why");
	why.setAttribute("role", "status");
	why.append(element("p", "needs-you__ask", reason), ...more.map((text) => element("p", "talk-ask__more", text)));
	item.append(why);
	const wrong = press ? press.problem : answer?.problem && t(answer.problem.key, answer.problem.values);
	if (wrong) {
		const problem = element("p", "needs-you__problem", wrong);
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	if (press && offered) {
		const goOn = element(
			"button",
			"needs-you__action needs-you__action--primary talk-ask__way",
			t(press.moving ? "agents.chat.recovery.goOnWithModelMoving" : "agents.chat.recovery.goOnWithModel", { model: offered.name }),
		);
		goOn.type = "button";
		placed.wire(goOn, pressKey(card), () => press.moving, press.run);
		item.append(goOn);
	}
	const canSwitch = atLimit || canSwitchAccount(failure);
	const switchAccount = canSwitch ? actions.switchAccount?.(card) : undefined;
	if (switchAccount) {
		const change = element("button", `needs-you__action ${press || waits ? "" : "needs-you__action--primary "}talk-ask__way`, t("account.action"));
		change.type = "button";
		change.disabled = press?.moving === true;
		change.addEventListener("click", switchAccount);
		item.append(change);
	}
	if (press) return item;
	const { retryTurn } = actions;
	const again = retryTurn && card.failure?.recoveries.some(({ kind }) => kind === "retry") &&
		(answer?.state === "sending" || canRetry(answer));
	const button = element(
		"button",
		`needs-you__action ${switchAccount || waits ? "" : "needs-you__action--primary "}talk-ask__way`,
		again ? t("chat.retry") : (actions.openLabel ?? t("home.needsYou.open")),
	);
	button.type = "button";
	if (again) presses.wire(button, key, () => answer?.state === "sending", () => retryTurn(card));
	else button.addEventListener("click", openCard);
	item.append(button);
	return item;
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
		if (target instanceof Element && target.closest("button, a, input, label, textarea, select, [role='button']")) {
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
	const item = element("li", "needs-you__card work-approval");
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = key;
	const openCard = () => actions.open(row.source);
	wireCardOpen(item, openCard);
	item.append(head);

	const { groups, changes, revision } = diffs.forRequest(key, pending);
	// Talk keeps identical markup. Even a change below the fold needs fresh handlers.
	if (groups.length) item.dataset.diffRevision = String(revision);
	item.append(element("p", "needs-you__ask", permissionTitle(rules, groups.length > 0)), ...groups);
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
		addPermissionAnswers(buttons, {
			card: item, key, rules, changes, refused: refusal !== undefined, presses, surface: "list",
			sending: () => answer?.state === "sending",
			answer: (value) => answerChat(card, pending.request_id, value),
		});
	}
	item.append(buttons);
	return item;
}

/** A single-choice question as its row draws it, whoever takes the answer. */
interface AskedInRow {
	readonly header?: string | null;
	readonly question: string;
	readonly options: Parameters<typeof hasOptionDescriptions>[0];
	/** The terminal takes an answer in the person's own words too. */
	readonly otherAnswer?: boolean;
	readonly sending: boolean;
	readonly problem?: string;
	/** What picking option `index` does, where it can be picked. */
	readonly pick: (index: number) => (() => void) | undefined;
}

function askedInRow(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>>,
	{ answerQuestion, answerChat }: WaitActions,
): AskedInRow | undefined {
	const key = needsYouKey(card);
	const asked = card.question && answerableQuestion(card.question.request);
	if (asked) {
		const answer = answers[key];
		return {
			...asked,
			sending: answer?.state === "sending",
			...(answer?.problem ? { problem: t(answer.problem) } : {}),
			pick: (index) => answerQuestion && (() => answerQuestion(card, asked.options[index].label)),
		};
	}
	if (card.chatRequest?.kind !== "question") return undefined;
	const { pending, question } = card.chatRequest;
	const answer = chatAnswers[key];
	return {
		...question,
		sending: answer?.state === "sending",
		...(answer?.problem ? { problem: t(answer.problem.key, answer.problem.values) } : {}),
		pick: (index) => {
			const payload = singleChoiceAnswer(question, index);
			return answerChat && payload && (() => answerChat(card, pending.request_id, payload));
		},
	};
}

/** Only the computer can confirm the menu still stands untouched. */
function renderResumeChoice(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: WaitActions,
	head: HTMLElement,
): HTMLElement {
	const { row } = card.view;
	const key = needsYouKey(card);
	const item = element("li", "needs-you__card work-approval");
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = key;
	const open = () => (actions.openTerminal ?? actions.open)(row.source);
	wireCardOpen(item, open);
	const ask = element("p", "needs-you__ask");
	ask.append(...drawParts(waitParts(card)));
	item.append(head, ask, element("p", "needs-you__elsewhere", t("home.resumeChoice.effect")));
	const answer = answers[key];
	if (answer?.problem) {
		const problem = element("p", "needs-you__problem", t(answer.problem));
		problem.setAttribute("role", "alert");
		item.append(problem);
	}
	const buttons = element("div", "needs-you__actions");
	const pick = actions.answerQuestion;
	const menu = card.resumeChoice;
	if (menu && pick && answer?.problem !== "chat.approval.unconfirmed") {
		const sending = () => answer?.state === "sending";
		const check = menu.remember ? element("input") : undefined;
		if (check) {
			const remember = element("label", "needs-you__remember");
			check.type = "checkbox";
			check.checked = checkedResumes.has(key);
			check.addEventListener("change", () => {
				if (check.checked) checkedResumes.add(key);
				else checkedResumes.delete(key);
				// In a wide window, the same menu can be on both sides.
				for (const peer of document.querySelectorAll<HTMLInputElement>(".needs-you__remember input")) {
					if (peer.closest<HTMLElement>("[data-request]")?.dataset.request === key) peer.checked = check.checked;
				}
			});
			presses.wire(check, key, sending);
			remember.append(check, t("home.resumeChoice.remember", {
				provider: PROVIDERS.claude.label,
				computer: sessionOrigin(row.source).label,
			}));
			item.append(remember);
		}
		for (const choice of menu.choices) {
			const button = element("button", "needs-you__action", t(`home.resumeChoice.${choice}`));
			button.type = "button";
			presses.wire(button, `${key}:${choice}`, sending, () =>
				pick(card, resumeOption(choice, check?.checked === true)));
			buttons.append(button);
		}
	}
	const terminal = element("button", "needs-you__action", t("home.resumeChoice.terminal"));
	terminal.type = "button";
	terminal.addEventListener("click", open);
	buttons.append(terminal);
	item.append(buttons);
	return item;
}

/** An agent's single-choice question answered in its row: a terminal agent's
 * (#2011), or a chat-owned one's (#2471). */
export function renderQuestionRow(
	card: NeedsYouCard,
	answers: Readonly<Record<string, ApprovalAnswer>>,
	actions: WaitActions,
	head: HTMLElement,
	chatAnswers: Readonly<Record<string, ChatRequestAnswer>> = {},
): HTMLElement {
	if (card.resumeChoice) return renderResumeChoice(card, answers, actions, head);
	const asked = askedInRow(card, answers, chatAnswers, actions);
	if (!asked) return renderApprovalRow(card, answers, actions, head, chatAnswers);
	const { row } = card.view;
	const key = needsYouKey(card);
	const picks = asked.options.map((_, index) => asked.pick(index));
	const item = element("li", "needs-you__card work-approval work-question");
	item.dataset.needsYou = row.sessionId;
	item.dataset.request = key;
	const openCard = () => actions.open(row.source);
	wireCardOpen(item, openCard);
	item.append(head);

	const header = asked.header?.trim();
	if (header) item.append(withMessageLang(element("p", "needs-you__header", header), header));
	item.append(withMessageLang(element("p", "needs-you__ask", asked.question), asked.question));
	if (asked.problem) {
		const problem = element("p", "needs-you__problem", asked.problem);
		problem.setAttribute("role", "alert");
		item.append(problem);
	}

	const described = hasOptionDescriptions(asked.options);
	const options = element(
		"div",
		described ? "needs-you__options needs-you__options--described" : "needs-you__options",
	);
	options.setAttribute("role", "group");
	options.setAttribute("aria-label", t("team.question.options"));
	asked.options.forEach((option, index) => {
		const button = questionOptionButton(option, "needs-you");
		const pick = picks[index];
		if (pick) presses.wire(button, key, () => asked.sending, pick);
		else button.disabled = true;
		options.append(button);
	});
	item.append(options);

	const buttons = element("div", "needs-you__actions");
	// In the agent's own conversation the terminal is no third answer: it
	// stands apart at the end, under what it is for, as on the chat's card.
	const inTalk = actions.openLabel !== undefined;
	if (inTalk && asked.otherAnswer && !asked.problem)
		buttons.append(element("p", "needs-you__words", t("chat.question.wordsInTerminal")));
	const open = element(
		"button",
		!picks.some(Boolean)
			? "needs-you__action needs-you__action--primary"
			: inTalk
				? "needs-you__action"
				: "needs-you__action needs-you__action--aside",
		actions.openLabel ?? t("home.needsYou.open"),
	);
	open.type = "button";
	open.addEventListener("click", openCard);
	buttons.append(open);
	item.append(buttons);
	return item;
}
