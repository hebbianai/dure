import { useEffect, useMemo } from "react";
import {
	nativeAgentQuestionOver,
	olderBackendOf,
	QUESTION_SETTLES_MS,
	useNativeAgentQuestionAnswering as useAnswerings,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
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
	const older = useBackendCompatibilityStore((state) =>
		olderBackendOf(agent, state),
	);
	const { open, change, close } = useAnswerings.getState();
	const pending = useMemo(() => pendingQuestion(runtime), [runtime]);
	const terminalEpoch = runtime?.terminalEpoch;
	useEffect(() => {
		if (!older && terminalEpoch && pending?.request.takesAnswers) {
			open(agent.id, terminalEpoch, pending);
		}
	}, [agent.id, older, terminalEpoch, pending, open]);

	const attentionId = answering?.question.attentionId;
	const over =
		answering !== undefined &&
		runtime !== undefined &&
		nativeAgentQuestionOver(runtime, answering);
	useEffect(() => {
		if (over && attentionId) close(agent.id, attentionId);
	}, [agent.id, attentionId, over, close]);

	const held = older ?? answering;
	const outcome = answering?.outcome;
	const elsewhere =
		!outcome &&
		nativeAgentRequests(runtime, undefined, held).stage === "answered";
	useEffect(() => {
		if (elsewhere && attentionId) {
			change(agent.id, attentionId, () => ({
				outcome: { state: "answered", atMs: Date.now() },
			}));
		}
	}, [agent.id, attentionId, elsewhere, change]);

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
	return held;
}
