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
import { showsFilesOutside } from "./agentChatFiles";
import type { AgentChatAnswer, AgentChatPending, AgentChatQuestion } from "./agentChatPendingWire";
import { t } from "./i18n";
import type { AgentChatAction, AgentChatActionAnswer } from "./ipc";

export type AgentChatPermission = Extract<AgentChatPending, { kind: "permission" }>;
export type AgentChatQuestionPending = Extract<AgentChatPending, { kind: "question" }>;

/** What allowing a permission request is called, by how long it holds. */
const ALLOW_LABELS: ReadonlyMap<string, string> = new Map([
	["once", "agentChat.permission.allow"],
	["turn", "agentChat.permission.allowForTurn"],
]);

/** What a card can show and offer for one chat-owned permission request. */
export interface PermissionRules {
	readonly toolName?: string;
	readonly summary?: string;
	readonly scope: string;
	readonly withFiles: boolean;
	/** Locale key for the Allow button when `allowable` holds. */
	readonly allowLabel?: string;
	/** Allow is offered only when the phone showed the whole request (#1735). */
	readonly allowable: boolean;
}

/** Evaluates a permission request by the shared whole-request rules (#1735). */
export function permissionRules(pending: AgentChatPermission): PermissionRules {
	const name = pending.tool_name?.trim() || pending.display_name?.trim();
	const scope = pending.allow_scope ?? "once";
	const withFiles = showsFilesOutside(pending) && scope === "once";
	// Read as a terminal agent's request is: what it can't show is not whole.
	const request = parseAgentApprovalRequest({
		toolName: name || t("agentChat.permission.unnamed"),
		summary: pending.summary ?? undefined,
		choices: [],
		whole: pending.whole === true || withFiles,
	});
	const allowLabel = ALLOW_LABELS.get(scope);
	const allowable = request?.whole === true && request.summary !== undefined && allowLabel !== undefined;
	return {
		...(name ? { toolName: request?.toolName ?? name } : {}),
		...(request?.summary !== undefined ? { summary: request.summary } : {}),
		scope,
		withFiles,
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

/** The `AgentChatAnswer` payload for allowing or denying a permission request. */
export function permissionAnswer(rules: PermissionRules, allow: boolean): AgentChatAnswer {
	return allow
		? {
				kind: "permission",
				allow: true,
				shown: rules.withFiles ? { scope: rules.scope, files: true } : { scope: rules.scope },
			}
		: { kind: "permission", allow: false };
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

/** What became of an answer sent to a chat-owned agent. */
export type AgentChatAnswerOutcome =
	| { readonly state: "done" }
	/** The owner approval sheet was cancelled or did not pass; nothing was sent. */
	| { readonly state: "cancelled" }
	| { readonly state: "failed"; readonly notice: AgentChatNotice };

/** Optional owner approval gate run before sending a permission answer. */
export type AdmitPermission = <T>(
	requestId: string,
	send: () => Promise<T>,
) => Promise<T | undefined>;

export interface SendAgentChatAnswerPort {
	readonly act: (action: AgentChatAction) => Promise<AgentChatActionAnswer>;
	readonly actionId: () => string;
	readonly admitPermission?: AdmitPermission;
}

/**
 * Sends one `AgentChatAnswer` to the computer, passing permission answers
 * through `admitPermission` when provided.
 */
export async function sendAgentChatAnswer(
	requestId: string,
	answer: AgentChatAnswer,
	port: SendAgentChatAnswerPort,
): Promise<AgentChatAnswerOutcome> {
	const send = () =>
		port.act({
			kind: "answer",
			actionId: port.actionId(),
			requestId,
			answer,
		});
	try {
		const result =
			answer.kind === "permission" && port.admitPermission
				? await port.admitPermission(requestId, send)
				: await send();
		if (result === undefined) return { state: "cancelled" };
		const notice = actionNotice("answer", result);
		if (result.state === "done" && !notice) return { state: "done" };
		return { state: "failed", notice: notice ?? actionError("answer") };
	} catch {
		return { state: "failed", notice: actionError("answer") };
	}
}
