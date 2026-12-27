/**
 * Shared rules and answering for a chat-owned agent's pending requests
 * (`AgentChatPending`, #562, #2471).
 *
 * Used by both the agent's own chat (`agentChatView.ts`) and the phone's
 * Home / Work / Talk cards (`workWaits.ts`, `homeChatRequests.ts`) so that
 * what can be allowed in place, what is sent back to the computer, and how a
 * refusal is worded follow one set of rules everywhere.
 */

import { parseAgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { type AgentChatNotice, actionError, actionNotice, questionAnswers } from "./agentChat";
import { type CardChanges, showsAllDiffs, showsFilesOutside } from "./agentChatFiles";
import type { AgentChatAnswer, AgentChatPending, AgentChatQuestion } from "./agentChatPendingWire";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";
import type { AgentChatAction, AgentChatActionAnswer } from "./ipc";
import type { RequestPresses } from "./requestPress";

type AgentChatPermission = Extract<AgentChatPending, { kind: "permission" }>;
type AgentChatQuestionPending = Extract<AgentChatPending, { kind: "question" }>;
type AgentChatQuestionOption = AgentChatQuestion["options"][number];

/** What allowing a permission request is called, by how long it holds. */
const ALLOW_LABELS: ReadonlyMap<string, string> = new Map([
	["once", "agentChat.permission.allow"],
	["turn", "agentChat.permission.allowForTurn"],
]);

/** What a card can show and offer for one chat-owned permission request. */
export interface PermissionRules {
	readonly pending: AgentChatPermission;
	readonly toolName?: string;
	readonly summary?: string;
	readonly scope: string;
	readonly withFiles: boolean;
	readonly withDiffs: boolean;
	/** Locale key for the Allow button when `allowable` holds. */
	readonly allowLabel?: string;
	/** Allow is offered only when the phone showed the whole request (#1735). */
	readonly allowable: boolean;
}

/** Evaluates a permission request by the shared whole-request rules (#1735). */
export function permissionRules(pending: AgentChatPermission): PermissionRules {
	const name = pending.tool_name?.trim() || pending.display_name?.trim();
	const scope = pending.allow_scope ?? "once";
	const hasDiffs = pending.files?.some((file) => file.diff !== undefined) === true;
	const withDiffs = hasDiffs && pending.whole_with_files === true && !pending.whole &&
		scope === "once" && showsAllDiffs(pending);
	const withFiles = hasDiffs ? withDiffs : showsFilesOutside(pending) && scope === "once";
	// Read as a terminal agent's request is: what it can't show is not whole.
	const request = parseAgentApprovalRequest({
		toolName: name || t("agentChat.permission.unnamed"),
		summary: pending.summary ?? undefined,
		choices: [],
		whole: pending.whole === true || withFiles,
	});
	const allowLabel = ALLOW_LABELS.get(scope);
	const allowable = request?.whole === true && allowLabel !== undefined &&
		(hasDiffs ? withDiffs : request.summary !== undefined);
	return {
		pending,
		...(name ? { toolName: request?.toolName ?? name } : {}),
		...(request?.summary !== undefined ? { summary: request.summary } : {}),
		scope,
		withFiles,
		withDiffs,
		...(allowLabel !== undefined ? { allowLabel } : {}),
		allowable,
	};
}

/** The heading sentence for a permission request card. */
export function permissionTitle(rules: PermissionRules, hasFiles: boolean): string {
	return rules.toolName
		? t("agentChat.permission.named", { tool: rules.toolName })
		: t(hasFiles ? "agentChat.permission.files" : "agentChat.permission.unnamed");
}

/** Whether Allow is offered for a permission request: the whole-request rules
 * hold and the computer has not refused Allow for this request (#3560). */
export function canAllowPermission(rules: PermissionRules, refusedOnComputer: boolean): boolean {
	return rules.allowable && rules.allowLabel !== undefined && !refusedOnComputer;
}

/** The option's trimmed description, or `undefined` when it carries none. */
export function optionDescription(option: AgentChatQuestionOption): string | undefined {
	const text = option.description?.trim();
	return text ? text : undefined;
}

/** Whether any option in `options` carries a description to show under its label. */
export function hasOptionDescriptions(options: readonly AgentChatQuestionOption[]): boolean {
	return options.some((option) => optionDescription(option) !== undefined);
}

/**
 * One option button of a question card, shared by the chat's own card and
 * Needs you cards (#3560). When the option carries a description, it is drawn
 * whole under the label inside the button so it is readable without hover.
 */
export function questionOptionButton(
	option: AgentChatQuestionOption,
	prefix: "agent-chat" | "needs-you" | "chat-question",
): HTMLButtonElement {
	const description = optionDescription(option);
	if (!description) {
		const button = withMessageLang(element("button", `${prefix}__option`, option.label), option.label);
		button.type = "button";
		return button;
	}
	const button = element("button", `${prefix}__option ${prefix}__option--described`);
	button.type = "button";
	button.append(
		withMessageLang(element("span", `${prefix}__option-label`, option.label), option.label),
		withMessageLang(element("span", `${prefix}__option-description`, description), description),
	);
	return button;
}

/** Read the card at the press. A complete wire request alone cannot prove the changes stood open. */
export function permissionAnswer(
	rules: PermissionRules,
	allow: boolean,
	changes?: CardChanges,
): AgentChatAnswer | undefined {
	if (!allow) return { kind: "permission", allow: false };
	if (!rules.allowable || (rules.withDiffs && !changes?.allOpen(rules.pending))) return undefined;
	return {
		kind: "permission",
		allow: true,
		shown: {
			scope: rules.scope,
			...(rules.withFiles ? { files: true } : {}),
			...(rules.withDiffs ? { diffs: true } : {}),
		},
	};
}

/** The same permission choices, hold and proof in Chat and the lists. */
export function addPermissionAnswers(
	actions: HTMLElement,
	{ card, key, rules, changes, refused, presses, sending, answer, surface }: {
		card: HTMLElement;
		key: string;
		rules: PermissionRules;
		changes: CardChanges;
		refused: boolean;
		presses: RequestPresses;
		sending: () => boolean;
		answer: (value: AgentChatAnswer) => void;
		surface: "chat" | "list";
	},
): void {
	const plain = surface === "chat" ? "pair-button pair-button--outline" : "needs-you__action";
	const primary = surface === "chat" ? "pair-button pair-button--solid" : "needs-you__action needs-you__action--primary";
	const allowKey = JSON.stringify([key, "allow"]);
	const choice = (allow: boolean, label: string) => {
		const button = element("button", allow ? primary : plain, t(label));
		button.type = "button";
		presses.wire(button, allow ? allowKey : key, sending, () => {
			const value = permissionAnswer(rules, allow, changes);
			if (value) answer(value);
		});
		return button;
	};
	actions.append(choice(false, "agentChat.permission.deny"));
	const label = canAllowPermission(rules, refused) ? rules.allowLabel : undefined;
	if (rules.pending.files?.some((file) => file.diff)) {
		// A second tap can hit a revealed line even while another file
		// stays folded. Keep focus and do not open the chat.
		const guard = (event: Event) => {
			if (!presses.holding(allowKey)) return;
			if (event.target instanceof Element && event.target.closest("button:enabled")) return;
			event.preventDefault();
			event.stopPropagation();
		};
		card.addEventListener("pointerdown", guard, true);
		card.addEventListener("click", guard, true);
	}
	if (changes.allOpen(rules.pending)) {
		if (label) actions.append(choice(true, label));
		return;
	}
	const show = label && element("button", `${plain} agent-chat__show-changes`, t("agentChat.files.showChanges"));
	if (show) {
		show.type = "button";
		show.addEventListener("click", changes.showAll);
		actions.append(show);
	}
	changes.whenRevealed(() => {
		presses.hold(allowKey);
		if (show && label && changes.allOpen(rules.pending)) show.replaceWith(choice(true, label));
	});
}

/**
 * A question that can be answered in one tap on a Home / Work card: one
 * single-choice question with non-empty option labels and no secret input.
 * Any other shape (multiple questions, multi-select, free-text only, secret)
 * opens the chat instead (#2471).
 */
export function inlineChatQuestion(pending: AgentChatPending): AgentChatQuestion | undefined {
	if (pending.kind !== "question" || pending.questions.length !== 1) return undefined;
	const [question] = pending.questions;
	if (
		question.multi_select ||
		question.is_secret ||
		question.options.length === 0 ||
		!question.options.every((option) => option.label.trim() !== "")
	) {
		return undefined;
	}
	return question;
}

/** The `AgentChatAnswer` payload for picking `optionIndex` on a single-choice question. */
export function singleChoiceAnswer(
	question: AgentChatQuestion,
	optionIndex: number,
): AgentChatAnswer | undefined {
	const answers = questionAnswers([question], [new Set([optionIndex])], [""]);
	return answers ? { kind: "question", answers } : undefined;
}

/** A chat-owned agent's pending request that a Home / Work / Talk card answers in place. */
export type HomeChatRequest =
	| {
			readonly kind: "permission";
			readonly pending: AgentChatPermission;
			readonly rules: PermissionRules;
	  }
	| {
			readonly kind: "question";
			readonly pending: AgentChatQuestionPending;
			readonly question: AgentChatQuestion;
	  };

/**
 * Picks the pending request a Needs you card shows in place, matching the wait
 * kind the computer reported. Only the first pending request of that kind is
 * considered so an earlier multi-choice question is never skipped.
 */
export function homeChatRequestFor(
	statusKind: string,
	pending: readonly AgentChatPending[] | undefined,
): HomeChatRequest | undefined {
	if (!pending || pending.length === 0) return undefined;
	if (statusKind === "approval") {
		const found = pending.find((item): item is AgentChatPermission => item.kind === "permission");
		return found ? { kind: "permission", pending: found, rules: permissionRules(found) } : undefined;
	}
	if (statusKind === "input") {
		const found = pending.find((item): item is AgentChatQuestionPending => item.kind === "question");
		if (!found) return undefined;
		const question = inlineChatQuestion(found);
		return question ? { kind: "question", pending: found, question } : undefined;
	}
	return undefined;
}

/** Latest answer state for one chat-owned agent request, keyed by `needsYouKey`. */
export interface ChatRequestAnswer {
	readonly requestId: string;
	readonly state: "sending" | "sent" | "failed";
	readonly problem?: AgentChatNotice;
}

/** Whether a failed turn's message can go again (#4290): not while it is on
 * its way, nor once it went or its computer can't say whether it did. */
export function canRetry(sent: ChatRequestAnswer | undefined): boolean {
	return !sent || (sent.state === "failed" && sent.problem?.key !== "agentChat.uncertain");
}

/** What became of an answer sent to a chat-owned agent. */
export type AgentChatAnswerOutcome =
	| { readonly state: "done" }
	/** The owner approval sheet was cancelled or did not pass; nothing was sent. */
	| { readonly state: "cancelled" }
	| {
			readonly state: "failed";
			readonly notice: AgentChatNotice;
			/** The computer refused Allow from this phone (`answer_on_computer`, #3560). */
			readonly answerOnComputer?: true;
	  };

export interface SendAgentChatAnswerPort {
	/** `undefined`: the approval sheet did not pass, so nothing was sent
	 * (`sendChatAction`). */
	readonly act: (action: AgentChatAction) => Promise<AgentChatActionAnswer | undefined>;
	readonly actionId: () => string;
}

/** Sends one `AgentChatAnswer` to the computer and says what became of it. */
export async function sendAgentChatAnswer(
	requestId: string,
	answer: AgentChatAnswer,
	port: SendAgentChatAnswerPort,
): Promise<AgentChatAnswerOutcome> {
	try {
		const result = await port.act({ kind: "answer", actionId: port.actionId(), requestId, answer });
		if (result === undefined) return { state: "cancelled" };
		const notice = actionNotice("answer", result);
		if (result.state === "done" && !notice) return { state: "done" };
		const answerOnComputer = result.state === "refused" && result.reason === "answer_on_computer";
		return {
			state: "failed",
			notice: notice ?? actionError("answer"),
			...(answerOnComputer ? { answerOnComputer: true as const } : {}),
		};
	} catch {
		return { state: "failed", notice: actionError("answer") };
	}
}
