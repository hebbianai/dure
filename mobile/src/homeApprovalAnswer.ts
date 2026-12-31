/** Answering an approval or a one-choice question from home's Needs you section. */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { resumeOption, RESUME_QUESTION } from "@/lib/agents/inputReason";
import { answerableQuestion } from "@/lib/agents/questionRequest";
import { sendApprovalAnswer, sendQuestionAnswer } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import { allowShown } from "./approvalUnshown";
import { type ApprovalAnswer, approvalAnswerProblem } from "./chat";
import type { ConversationSession } from "./ipc";
import { needsYouKey } from "./workWaits";
import type { NeedsYouCard } from "./homeProjection";

/** Home's latest answers, each under the card it answers (`needsYouKey`). */
export type HomeApprovalAnswers = Readonly<Record<string, ApprovalAnswer>>;

/** What the person pressed: an approval's choice, or a question's option by
 * its label. */
export type HomeAnswer = AgentApprovalChoice | { readonly option: string };

export interface HomeApprovalPort {
	answers(): HomeApprovalAnswers;
	update(answers: HomeApprovalAnswers): void;
	/** The approval sheet the answer passes. */
	gate(): ApprovalGate;
	openTerminal(): void;
}

type Send = (
	...to: [ApprovalGate, string, string, ConversationSession, string, string]
) => ReturnType<typeof sendApprovalAnswer>;

/** The answer `picked` is to what `card` waits on, or nothing. */
function answerOf({ approval, question, resumeChoice }: NeedsYouCard, picked: HomeAnswer): Send | undefined {
	if (typeof picked === "string")
		return approval && ((...to) => sendApprovalAnswer(...to, picked, allowShown(approval.request, picked)));
	if (resumeChoice?.choices.some((choice) => picked.option === resumeOption(choice, false) ||
		(resumeChoice.remember && picked.option === resumeOption(choice, true))))
		return (...to) => sendQuestionAnswer(...to, RESUME_QUESTION, picked.option);
	const asked = question && answerableQuestion(question.request);
	return asked && ((...to) => sendQuestionAnswer(...to, asked.question, picked.option));
}

/**
 * Answers a Needs you card's approval or question on its computer, past the same approval
 * sheet as the chat's card or a key in the terminal. The card leaves once the
 * answer landed, which is what this returns; the next catalog read takes the
 * agent out of the section when it moves on.
 */
export async function answerHomeApproval(
	card: NeedsYouCard,
	picked: HomeAnswer,
	port: HomeApprovalPort,
): Promise<boolean> {
	const { source } = card.view.row;
	if (source.kind !== "hub") return false;
	const send = answerOf(card, picked);
	const attentionId = (card.approval ?? card.question ?? card.resumeChoice)?.attentionId;
	if (!send || !attentionId) return false;
	const key = needsYouKey(card);
	if (port.answers()[key]?.state === "sending") return false;
	const settle = (answer: ApprovalAnswer | undefined) => {
		const { [key]: _settled, ...others } = port.answers();
		port.update(answer ? { ...others, [key]: answer } : others);
	};
	settle({ attentionId, state: "sending" });
	const { session } = source;
	const target = {
		boxId: session.box_id,
		workspaceId: session.workspace_id,
		sessionId: session.session_id,
	};
	let next: ApprovalAnswer | undefined;
	try {
		const result = await send(port.gate(), key, source.hubId, target, session.terminal_epoch, attentionId);
		if (card.resumeChoice && result?.state === "refused" && result.code === "attention_changed") port.openTerminal();
		const problem = result && approvalAnswerProblem(result);
		if (problem) next = { attentionId, state: "failed", problem };
		else if (result) next = { attentionId, state: "sent" };
	} catch {
		next = { attentionId, state: "failed", problem: "chat.approval.failed" };
	}
	settle(next);
	return next?.state === "sent";
}
