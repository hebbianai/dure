import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import type { PendingQuestion } from "@/lib/agents/questionRequest";

/** A native agent's pending approval or question as the desktop chat shows it
 * on the shared pending-request card. The Host's attention names it, so a new
 * request is a new card, and the agent's terminal generation is its runtime. */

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
 * options, in the payload every question card reads (`parsePendingQuestions`). */
export function nativeAgentQuestionCardRequest(
	question: PendingQuestion,
	place: NativeAgentRequestPlace,
): AgentPendingRequestV1 {
	const questions = question.request.questions.map(
		({ otherAnswer, ...asked }) => ({
			...asked,
			...(otherAnswer ? { allowOther: true } : {}),
		}),
	);
	return nativeAgentPendingRequest(place, question.attentionId, "question", {
		input: { questions },
	});
}
