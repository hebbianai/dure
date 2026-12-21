import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { AgentPendingRequestCard } from "@/components/agents/chat/AgentPendingRequestCard";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import {
	nativeAgentApprovalCardRequest,
	nativeAgentApprovalChoice,
	nativeAgentApprovalDecisions,
} from "@/lib/agents/chat/nativeAgentApproval";
import { nativeAgentPromptBackendProfileId } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import {
	type NativeAgentRequestAnswer,
	nativeAgentQuestionCardRequest,
	nativeAgentQuestionOption,
	presentNativeAgentAnswerError,
} from "@/lib/agents/chat/nativeAgentPendingRequest";
import {
	type NativeAgentRequests,
	nativeAgentRequests,
} from "@/lib/agents/chat/nativeAgentRequests";
import { t } from "@/lib/i18n";
import {
	answerNativeAgentApproval,
	answerNativeAgentQuestion,
} from "@/lib/ipc/dureAgentNativeInput";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import type { Agent } from "@/types";

/** Where a surface keeps its one answer to the request it shows: the Chat's
 * runtime-owned conversation state, or the Work conversation's own. */
export interface NativeAgentRequestAnswerState {
	readonly requestAnswer: NativeAgentRequestAnswer | undefined;
	setRequestAnswer(answer: NativeAgentRequestAnswer | undefined): void;
}

/** The request a native terminal agent waits on, with the answers this
 * surface gives it. */
export interface NativeAgentRequestsView extends NativeAgentRequests {
	readonly agentId: string;
	readonly terminalEpoch?: string;
	answerApproval(answer: unknown): void;
	answerQuestion(answer: unknown): void;
}

/** The one answer path every surface of a native agent's approval or
 * question takes (#3085): the Host's attention response, for the exact
 * request and terminal generation shown. One answer per request: the Host
 * refuses a second one anyway, and the card stays answerable after a
 * failure only to say why and offer the terminal. */
export function useNativeAgentRequests(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
	{ requestAnswer, setRequestAnswer }: NativeAgentRequestAnswerState,
): NativeAgentRequestsView {
	const requests = nativeAgentRequests(runtime, requestAnswer);
	const { approval, question, answerable, answer } = requests;
	const terminalEpoch = runtime?.terminalEpoch;
	const sendAnswer = async (
		attentionId: string,
		send: (target: {
			agentId: string;
			backendProfileId: string;
			expectedTerminalEpoch: string;
		}) => Promise<unknown>,
	) => {
		if (answer?.state === "sending" || terminalEpoch === undefined) return;
		setRequestAnswer({ attentionId, state: "sending" });
		try {
			await send({
				agentId: agent.id,
				backendProfileId: nativeAgentPromptBackendProfileId(agent),
				expectedTerminalEpoch: terminalEpoch,
			});
			setRequestAnswer({ attentionId, state: "sent" });
		} catch (cause) {
			setRequestAnswer({
				attentionId,
				state: "failed",
				failure: nativeAgentInputFailure(cause),
			});
		}
	};
	return {
		...requests,
		agentId: agent.id,
		...(terminalEpoch !== undefined ? { terminalEpoch } : {}),
		answerApproval: (value) => {
			const choice =
				approval && nativeAgentApprovalChoice(approval.request, value);
			if (!approval || !choice) return;
			void sendAnswer(approval.attentionId, (target) =>
				answerNativeAgentApproval(
					target,
					approval.attentionId,
					choice,
					// "Always allow" names the rule its card showed.
					...(choice === "approve_always"
						? [{ alwaysRule: approval.request.alwaysRule }]
						: []),
				),
			);
		},
		answerQuestion: (value) => {
			const option = answerable && nativeAgentQuestionOption(answerable, value);
			if (!question || !answerable || !option) return;
			void sendAnswer(question.attentionId, (target) =>
				answerNativeAgentQuestion(
					target,
					question.attentionId,
					answerable.question,
					option,
				),
			);
		},
	};
}

/** The card of the approval or question a native agent waits on, the same
 * on every surface that shows it: what it asks, what it leaves to the
 * terminal, and its answers, or where it is answered when not here. */
export function NativeAgentRequestCards({
	requests,
	onContinueInTerminal,
	className,
}: {
	requests: NativeAgentRequestsView;
	/** Shows the terminal itself, for what the card cannot answer; absent
	 * where no terminal can be shown from here. */
	onContinueInTerminal?: () => void;
	className?: string;
}) {
	const { approval, question, answerable, answer, terminalEpoch } = requests;
	if ((!approval && !question) || terminalEpoch === undefined) return null;
	const place = { agentId: requests.agentId, terminalEpoch };
	const busy = answer?.state === "sending";
	const answerError =
		answer?.state === "failed" && answer.failure
			? presentNativeAgentAnswerError(answer.failure)
			: undefined;
	// Why the last answer did not land, or where the request is answered.
	const notice = (inTerminal: string) =>
		requests.answersInTerminal ? (
			<AnswerInTerminal
				message={t(inTerminal)}
				onContinueInTerminal={onContinueInTerminal}
			/>
		) : (
			answerError && (
				<ChatAlert className="items-center" role="alert">
					<ActionErrorText presentation={answerError} />
					{onContinueInTerminal && (
						<Button
							type="button"
							variant="outline"
							size="xs"
							className={CHAT_QUIET_ACTION}
							onClick={onContinueInTerminal}
						>
							{t("agents.nativeChat.answer.openTerminal")}
						</Button>
					)}
				</ChatAlert>
			)
		);
	return (
		<div className={className}>
			{approval ? (
				<AgentPendingRequestCard
					pending={nativeAgentApprovalCardRequest(approval, place)}
					permissionDecisions={nativeAgentApprovalDecisions(approval.request)}
					alwaysRule={approval.request.alwaysRule}
					busy={busy}
					onAnswer={requests.answerApproval}
					// What the card leaves to the terminal, said beside its answers
					// in plain words.
					aside={
						requests.unshown &&
						t(`agents.nativeChat.approval.unshown.${requests.unshown}`)
					}
					notice={notice("agents.nativeChat.approval.inTerminal")}
				/>
			) : (
				question && (
					<AgentPendingRequestCard
						pending={nativeAgentQuestionCardRequest(question, place)}
						busy={busy}
						onAnswer={requests.answerQuestion}
						answersElsewhere={!answerable}
						questionDeclinable={false}
						notice={notice("agents.nativeChat.question.inTerminal")}
					/>
				)
			)}
		</div>
	);
}

/** Where a request shown above is answered, and the way there. */
function AnswerInTerminal({
	message,
	onContinueInTerminal,
}: {
	message: string;
	onContinueInTerminal?: () => void;
}) {
	return (
		<div className="flex flex-wrap items-center justify-end gap-2">
			<p className="min-w-0 flex-1 leading-4 text-foreground">{message}</p>
			{onContinueInTerminal && (
				<Button type="button" size="sm" onClick={onContinueInTerminal}>
					{t("agents.nativeChat.answer.openTerminal")}
				</Button>
			)}
		</div>
	);
}
