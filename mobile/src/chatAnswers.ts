/**
 * The answers a terminal agent's chat gives from the phone: one of its
 * approval's choices, or an option of its question (#2011). Both leave past
 * the same gate, and the chat keeps where its last one stands, so that a card
 * says why an answer did not land and leaves once one did.
 */

import type { AgentApprovalChoice, PendingApproval } from "@/lib/agents/approvalRequest";
import { type PendingQuestion, pendingQuestion } from "@/lib/agents/questionRequest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { sendAttachedApprovalAnswer, sendAttachedQuestionAnswer } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { type AllowShown, allowShown } from "./approvalUnshown";
import { type ApprovalAnswer, approvalAnswerProblem } from "./chat";
import type { QuestionAnswering } from "./chatQuestionCard";
import { t } from "./i18n";
import type { ConversationSession, HubProbeSession } from "./ipc";

export interface ChatAnswerOptions {
	/**
	 * Answer the agent's pending approval on the computer. Given only when the
	 * catalog entry carries `approval_answer`; without it the chat says the
	 * agent is asking in the terminal, as before. Resolves `undefined` when
	 * nothing was sent (the owner did not pass the approval sheet).
	 */
	readonly answerApproval?: (
		attentionId: string,
		choice: AgentApprovalChoice,
		terminalEpoch: string,
		shown: AllowShown | undefined,
	) => Promise<AgentPromptAnswer | undefined>;
	/**
	 * Pick an option of the agent's pending question on the computer, by its
	 * label. Given only when the catalog entry carries `question_answer`;
	 * without it the question is read here and answered in the terminal.
	 * Resolves `undefined` as `answerApproval` does.
	 */
	readonly answerQuestion?: (
		attentionId: string,
		question: string,
		option: string,
		terminalEpoch: string,
	) => Promise<AgentPromptAnswer | undefined>;
}

/** The answers the computer `hubId` takes for `session`, each past the same
 * approval sheet as a key typed in the terminal. */
export function hubChatAnswers(
	session: Partial<HubProbeSession>,
	hubId: string,
	target: ConversationSession,
	attached: () => ApprovalGate | undefined,
	home: () => ApprovalGate,
): ChatAnswerOptions {
	return {
		...(session.approval_answer === true
			? {
					answerApproval: (attentionId, choice, terminalEpoch, shown) =>
						sendAttachedApprovalAnswer(attached(), home, hubId, target, terminalEpoch, attentionId, choice, shown),
				}
			: {}),
		...(session.question_answer === true
			? {
					answerQuestion: (attentionId, question, option, terminalEpoch) =>
						sendAttachedQuestionAnswer(attached(), home, hubId, target, terminalEpoch, attentionId, question, option),
				}
			: {}),
	};
}

export interface ChatAnswers {
	/** Names a request among every one this chat shows: a Host counts its
	 * attention ids from the start of each terminal. */
	key(attentionId: string): string;
	/** This chat's last answer, if it was to `attentionId`. */
	to(attentionId: string): ApprovalAnswer | undefined;
	approve(pending: PendingApproval, choice: AgentApprovalChoice): Promise<void>;
	/** The question to show for `runtime`, and how it is answered from here. */
	question(runtime: AgentRuntimeState | undefined): {
		readonly pending?: PendingQuestion;
		readonly answering?: QuestionAnswering;
		/** Its answer is typed, and the agent has not moved on yet. */
		readonly answered: boolean;
	};
	dispose(): void;
}

export function createChatAnswers(
	options: ChatAnswerOptions,
	terminalEpoch: () => string,
	changed: () => void,
): ChatAnswers {
	let last: (ApprovalAnswer & { readonly key: string }) | undefined;
	let disposed = false;
	const key = (attentionId: string) => JSON.stringify([terminalEpoch(), attentionId]);
	const to = (attentionId: string) => (last?.key === key(attentionId) ? last : undefined);
	const send = async (
		attentionId: string,
		answer: (epoch: string) => Promise<AgentPromptAnswer | undefined>,
	) => {
		if (to(attentionId)?.state === "sending") return;
		const named = key(attentionId);
		const sending = { key: named, attentionId, state: "sending" } as const;
		last = sending;
		changed();
		let next: ApprovalAnswer | undefined;
		try {
			const result = await answer(terminalEpoch());
			const problem = result && approvalAnswerProblem(result);
			next = result === undefined
				? undefined
				: problem
					? { attentionId, state: "failed", problem }
					: { attentionId, state: "sent" };
		} catch {
			next = { attentionId, state: "failed", problem: "chat.approval.failed" };
		}
		// The person may have answered the next request meanwhile.
		if (disposed || last !== sending) return;
		last = next && { ...next, key: named };
		changed();
	};
	return {
		key,
		to,
		async approve({ attentionId, request }, choice) {
			const answer = options.answerApproval;
			if (answer) await send(attentionId, (epoch) => answer(attentionId, choice, epoch, allowShown(request, choice)));
		},
		question(runtime) {
			const pending = pendingQuestion(runtime);
			const given = pending && to(pending.attentionId);
			if (!pendingRequestShown(pending, given)) return { answered: pending !== undefined };
			const answer = options.answerQuestion;
			if (!answer) return { pending, answered: false };
			const { attentionId } = pending;
			return {
				pending,
				answered: false,
				answering: {
					key: key(attentionId),
					sending: given?.state === "sending",
					...(given?.problem ? { problem: t(given.problem) } : {}),
					pick: (question, option) =>
						void send(attentionId, (epoch) => answer(attentionId, question, option, epoch)),
				},
			};
		},
		dispose() {
			disposed = true;
		},
	};
}
