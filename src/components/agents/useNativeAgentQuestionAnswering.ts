import { useEffect, useMemo } from "react";
import {
	answerUnconfirmed,
	nativeAgentQuestionOver,
	questionBackendOf,
	QUESTION_SETTLES_MS,
	useNativeAgentQuestionAnswering as useAnswerings,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { Agent } from "@/types";

/** What this window holds of the answers to all questions `agent` asks at
 * once. Every surface that shows the question keeps it in step with the Host:
 * it begins when the Host takes answers, and goes with the question. */
export function useNativeAgentQuestionAnswering(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
) {
	const answering = useAnswerings((state) => state.byAgent.get(agent.id));
	const backend = useBackendCompatibilityStore((state) =>
		questionBackendOf(agent, state),
	);
	const { open, change, close } = useAnswerings.getState();
	const pending = useMemo(() => pendingQuestion(runtime), [runtime]);
	const terminalEpoch = runtime?.terminalEpoch;
	useEffect(() => {
		if (backend === "current" && terminalEpoch && pending?.request.takesAnswers) {
			open(agent.id, terminalEpoch, pending);
		}
	}, [agent.id, backend, terminalEpoch, pending, open]);

	const attentionId = answering?.question.attentionId;
	const over =
		answering !== undefined &&
		runtime !== undefined &&
		nativeAgentQuestionOver(runtime, answering);
	const outcome = answering?.outcome;
	// Even if the question ended during Send, give the person time to read
	// that the receipt was lost. A new question or terminal replaces it at once.
	const unconfirmedAt =
		!runtime?.attentionId &&
		terminalEpoch === answering?.terminalEpoch &&
		outcome?.state === "failed" &&
		answerUnconfirmed(outcome.failure)
			? outcome.failure.atMs
			: undefined;
	useEffect(() => {
		if (!over || !attentionId) return;
		if (unconfirmedAt === undefined) return close(agent.id, attentionId);
		const timer = setTimeout(
			() => close(agent.id, attentionId),
			Math.max(0, unconfirmedAt + QUESTION_SETTLES_MS - Date.now()),
		);
		return () => clearTimeout(timer);
	}, [agent.id, attentionId, over, unconfirmedAt, close]);

	// A question still open a while after it was answered was not answered.
	const settles =
		(outcome?.state === "sent" && !outcome.late) ||
		(outcome?.state === "answered" && !outcome.said)
			? outcome
			: undefined;
	useEffect(() => {
		if (!settles || !attentionId) return;
		const timer = setTimeout(
			() =>
				change(agent.id, attentionId, (now) =>
					now.outcome === settles
						? {
								outcome:
									settles.state === "sent"
										? { ...settles, late: true }
										: { ...settles, said: true },
							}
						: {},
				),
			Math.max(0, settles.atMs + QUESTION_SETTLES_MS - Date.now()),
		);
		return () => clearTimeout(timer);
	}, [agent.id, attentionId, settles, change]);
	return { backend, answering };
}
