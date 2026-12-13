/** Answering an approval from home's Needs you section. */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { allowShown } from "./approvalUnshown";
import { type ApprovalAnswer, approvalAnswerProblem } from "./chat";
import { needsYouKey } from "./homeNeedsYou";
import type { NeedsYouCard } from "./homeProjection";
import type { ipc } from "./ipc";

/** Home's latest answers, each under the card it answers (`needsYouKey`). */
export type HomeApprovalAnswers = Readonly<Record<string, ApprovalAnswer>>;

export interface HomeApprovalPort {
	answers(): HomeApprovalAnswers;
	update(answers: HomeApprovalAnswers): void;
	/** `send` past the approval sheet of the card `key`, or undefined when the
	 * person turned the sheet down. */
	admit<T>(key: string, send: () => Promise<T>): Promise<T | undefined>;
	send: typeof ipc.hubAgentApprovalAnswer;
}

/**
 * Answers a Needs you card's approval on its computer, past the same approval
 * sheet as the chat's card or a key in the terminal. The card leaves once the
 * answer landed, which is what this returns; the next catalog read takes the
 * agent out of the section when it moves on.
 */
export async function answerHomeApproval(
	card: NeedsYouCard,
	choice: AgentApprovalChoice,
	port: HomeApprovalPort,
): Promise<boolean> {
	const { source } = card.view.row;
	if (source.kind !== "hub" || !card.approval) return false;
	const { attentionId, request } = card.approval;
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
		const result = await port.admit(key, () =>
			port.send(
				source.hubId,
				target,
				session.terminal_epoch,
				attentionId,
				choice,
				allowShown(request, choice),
			),
		);
		const problem = result && approvalAnswerProblem(result);
		if (problem) next = { attentionId, state: "failed", problem };
		else if (result) next = { attentionId, state: "sent" };
	} catch {
		next = { attentionId, state: "failed", problem: "chat.approval.failed" };
	}
	settle(next);
	return next?.state === "sent";
}
