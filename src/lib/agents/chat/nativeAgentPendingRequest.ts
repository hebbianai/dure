import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import type { NativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import type { PendingAnswerState } from "@/lib/agents/pendingAnswer";
import {
	type AgentQuestion,
	answerableQuestion,
	type PendingQuestion,
} from "@/lib/agents/questionRequest";
import { t } from "@/lib/i18n";

/** A native agent's pending approval or question as the desktop chat shows it
 * on the shared pending-request card, and the chat's answer to it. The Host's
 * attention names it, so a new request is a new card, and the agent's
 * terminal generation is its runtime. */

/** Which agent and terminal generation the request waits in. */
export interface NativeAgentRequestPlace {
	readonly agentId: string;
	readonly terminalEpoch: string;
}

/** The card for the request the Host names `attentionId`, with `payload` in
 * the shape every card of its kind reads. */
export function nativeAgentPendingRequest(
	{ agentId, terminalEpoch }: NativeAgentRequestPlace,
	attentionId: string,
	kind: AgentPendingRequestV1["request"]["kind"],
	payload: unknown,
): AgentPendingRequestV1 {
	return {
		interactionSessionId: `native:${agentId}`,
		runtime: { runtimeGeneration: terminalEpoch, providerEpoch: "native" },
		request: {
			requestId: attentionId,
			kind,
			turnId: null,
			clientMessageId: attentionId,
			payload,
			createdAtMs: 0,
		},
	};
}

/** The question as the card renders it: each question, its header and its
 * options, in the payload every question card reads (`parsePendingQuestions`).
 * One the card answers with a key (`byKey`) offers its options alone: the
 * answer in the person's own words is given in the terminal. */
export function nativeAgentQuestionCardRequest(
	question: PendingQuestion,
	place: NativeAgentRequestPlace,
	byKey = answerableQuestion(question.request) !== undefined,
): AgentPendingRequestV1 {
	const questions = question.request.questions.map(
		({ otherAnswer, exactQuestion: _, options, ...asked }) => ({
			...asked,
			options: options.map(({ exactLabel: _, ...option }) => option),
			...(otherAnswer && !byKey ? { allowOther: true } : {}),
		}),
	);
	return nativeAgentPendingRequest(place, question.attentionId, "question", {
		input: { questions },
	});
}

/** The option a card's answer picks for `question`, the question the card
 * answers: one of its own options' labels, and nothing for anything else. */
export function nativeAgentQuestionOption(
	question: AgentQuestion,
	answer: unknown,
): string | undefined {
	const record = (value: unknown) =>
		value !== null && typeof value === "object"
			? (value as Record<string, unknown>)
			: undefined;
	const picked = record(record(answer)?.answers)?.[question.question];
	return question.options.find((option) => option.label === picked)?.label;
}

/** One answer from this chat, kept by the pane for the approval or question
 * it names. */
export interface NativeAgentRequestAnswer extends PendingAnswerState {
	readonly failure?: NativeAgentInputFailure;
}

const ANSWER_ERROR_COPY: Record<string, string> = {
	agent_runtime_native_answer_changed: "agents.nativeChat.answer.error.changed",
	agent_runtime_native_changed: "agents.nativeChat.answer.error.changed",
	agent_runtime_native_answer_unavailable:
		"agents.nativeChat.answer.error.unavailable",
	agent_runtime_native_answer_unsupported:
		"agents.nativeChat.answer.error.unavailable",
	backend_transport_capability_missing:
		"agents.nativeChat.answer.error.unavailable",
	agent_runtime_native_answer_unconfirmed:
		"agents.nativeChat.answer.error.unconfirmed",
	backend_request_deadline_exceeded:
		"agents.nativeChat.answer.error.unconfirmed",
};

/** Whether answers to an ask were refused because someone answered it before:
 * a key in the terminal, another window or a phone. Nothing failed then. The
 * Host also says "changed" after any key in the terminal, such as an arrow, so
 * that alone is no answer while the question is still `open`. */
export function nativeAgentQuestionAnsweredFirst(
	{ code }: NativeAgentInputFailure,
	open: boolean,
): boolean {
	return (
		code === "agent_runtime_native_already_answered" ||
		(code === "agent_runtime_native_answer_changed" && !open)
	);
}

/** Why an answer did not land, as one sentence; the card then offers the
 * terminal. The token and when it failed stay as the diagnostic detail. */
export function presentNativeAgentAnswerError({
	code,
	atMs,
}: NativeAgentInputFailure): ActionErrorPresentation {
	return {
		message: t(
			ANSWER_ERROR_COPY[code] ?? "agents.nativeChat.answer.error.failed",
		),
		detail: code,
		atMs,
	};
}
