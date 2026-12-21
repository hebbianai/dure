import {
	type ApprovalUnshown,
	approvalUnshown,
	type PendingApproval,
	pendingApproval,
} from "@/lib/agents/approvalRequest";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { pendingRequestShown } from "@/lib/agents/pendingAnswer";
import {
	type AgentQuestion,
	answerableQuestion,
	type PendingQuestion,
	pendingQuestion,
} from "@/lib/agents/questionRequest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

/** The approval or question a native terminal agent waits on, as every
 * surface that answers it shows it: the Chat composer and the Work
 * conversation (#3085) read the same request from the Host and answer it
 * the same way. */
export interface NativeAgentRequests {
	readonly approval?: PendingApproval;
	readonly question?: PendingQuestion;
	/** The question the card answers, when it answers one. */
	readonly answerable?: AgentQuestion;
	/** The card takes an answer here. */
	readonly answersHere: boolean;
	/** A request is shown and only the terminal answers it: the card says so
	 * and leads there. */
	readonly answersInTerminal: boolean;
	/** What the approval card leaves to the terminal, said beside its answers. */
	readonly unshown?: ApprovalUnshown;
	/** This surface's answer to the request shown. */
	readonly answer?: NativeAgentRequestAnswer;
}

/** The request `runtime` waits on, shown until this surface's answer to it
 * (`requestAnswer`) reached the terminal; the Host then moves on by itself. */
export function nativeAgentRequests(
	runtime: HmuxAgentRuntimeState | undefined,
	requestAnswer: NativeAgentRequestAnswer | undefined,
): NativeAgentRequests {
	const shown = <T extends { readonly attentionId: string }>(
		pending: T | undefined,
	) => (pendingRequestShown(pending, requestAnswer) ? pending : undefined);
	const approval = shown(pendingApproval(runtime));
	const question = shown(pendingQuestion(runtime));
	const asked = approval ?? question;
	const answerable = question && answerableQuestion(question.request);
	const answersHere =
		(approval !== undefined && approval.request.choices.length > 0) ||
		answerable !== undefined;
	const unshown = approval && approvalUnshown(approval.request);
	return {
		...(approval ? { approval } : {}),
		...(question ? { question } : {}),
		...(answerable ? { answerable } : {}),
		answersHere,
		answersInTerminal: asked !== undefined && !answersHere,
		...(unshown ? { unshown } : {}),
		...(asked && requestAnswer?.attentionId === asked.attentionId
			? { answer: requestAnswer }
			: {}),
	};
}
