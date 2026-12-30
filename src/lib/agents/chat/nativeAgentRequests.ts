import {
	type ApprovalUnshown,
	approvalUnshown,
	type PendingApproval,
	pendingApproval,
} from "@/lib/agents/approvalRequest";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import {
	nativeAgentKeyStage,
	type NativeAgentQuestionAnswering,
	type NativeAgentQuestionStage,
	nativeAgentQuestionStage,
	type QuestionBackend,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { hostWaitOf } from "@/lib/agents/inputReason";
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
	readonly resumeChoice?: { readonly attentionId: string };
	/** The question the card answers with a key, when it answers one so. */
	readonly answerable?: AgentQuestion;
	/** Where a whole ask stands, or why a key can only be given in the terminal. */
	readonly stage?: NativeAgentQuestionStage;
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

/** The stages with an answer still to give in the terminal. */
const STAGES_IN_TERMINAL: ReadonlySet<NativeAgentQuestionStage> = new Set([
	"not_taken",
	"failed",
	"terminal",
]);

/** The request `runtime` waits on, shown until this surface's answer to it
 * (`requestAnswer`) reached the terminal; the Host then moves on by itself.
 * `answering` is what this window holds of answers to a whole ask. */
export function nativeAgentRequests(
	runtime: HmuxAgentRuntimeState | undefined,
	requestAnswer: NativeAgentRequestAnswer | undefined,
	backend: QuestionBackend = "current",
	answering?: NativeAgentQuestionAnswering,
): NativeAgentRequests {
	const shown = <T extends { readonly attentionId: string }>(
		pending: T | undefined,
	) => (pendingRequestShown(pending, requestAnswer) ? pending : undefined);
	const approval = shown(pendingApproval(runtime));
	const wait = runtime?.attention === "input_required" ? hostWaitOf(runtime) : undefined;
	const resumeChoice = shown(wait?.reason === "resume_choice" ? wait : undefined);
	const keyed = approval ?? resumeChoice;
	const { question, stage } = keyed
		? { stage: nativeAgentKeyStage(keyed.attentionId, backend, requestAnswer) }
		: nativeAgentQuestionStage(
				runtime,
				shown(pendingQuestion(runtime)),
				backend,
				answering,
				requestAnswer,
			);
	const asked = keyed ?? question;
	const answerable =
		question && !stage ? answerableQuestion(question.request) : undefined;
	const answersHere =
		(resumeChoice !== undefined && !stage) ||
		(approval !== undefined && !stage && approval.request.choices.length > 0) ||
		answerable !== undefined ||
		stage === "open" ||
		stage === "sending";
	const unshown = approval && answersHere && approvalUnshown(approval.request);
	return {
		...(approval ? { approval } : {}),
		...(resumeChoice ? { resumeChoice } : {}),
		...(question ? { question } : {}),
		...(answerable ? { answerable } : {}),
		...(stage ? { stage } : {}),
		answersHere,
		answersInTerminal:
			asked !== undefined &&
			!answersHere &&
			(!stage || STAGES_IN_TERMINAL.has(stage)),
		...(unshown ? { unshown } : {}),
		...(asked && requestAnswer?.attentionId === asked.attentionId
			? { answer: requestAnswer }
			: {}),
	};
}
