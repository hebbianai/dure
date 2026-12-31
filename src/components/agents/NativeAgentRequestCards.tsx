import { useEffect, useRef, useState } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { AgentPendingRequestCard } from "@/components/agents/chat/AgentPendingRequestCard";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useNativeAgentQuestionAnswering } from "@/components/agents/useNativeAgentQuestionAnswering";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { Button } from "@/components/ui/button";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	nativeAgentApprovalCardRequest,
	nativeAgentApprovalChoice,
	nativeAgentApprovalDecisions,
} from "@/lib/agents/chat/nativeAgentApproval";
import { nativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import {
	type NativeAgentRequestAnswer,
	nativeAgentQuestionAnsweredFirst,
	nativeAgentQuestionCardRequest,
	nativeAgentQuestionOption,
	presentNativeAgentAnswerError,
} from "@/lib/agents/chat/nativeAgentPendingRequest";
import {
	ANSWER_QUESTIONS_CAPABILITY,
	type NativeAgentQuestionAnswering,
	type NativeAgentQuestionDraft,
	nativeAgentQuestionAnswers,
	useNativeAgentQuestionAnswering as useAnswerings,
	withOption,
	withOwnWords,
} from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import {
	type NativeAgentRequests,
	nativeAgentRequests,
} from "@/lib/agents/chat/nativeAgentRequests";
import {
	type AgentQuestion,
	answerableQuestion,
	type PendingQuestion,
} from "@/lib/agents/questionRequest";
import { RESUME_QUESTION, type ResumeChoice, resumeOption } from "@/lib/agents/inputReason";
import { t } from "@/lib/i18n";
import {
	answerNativeAgentApproval,
	answerNativeAgentQuestion,
	answerNativeAgentQuestions,
} from "@/lib/ipc/dureAgentNativeInput";
import { dureBackendCapabilityMissing } from "@/lib/ipc/dureBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { type Agent, PROVIDERS } from "@/types";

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
	readonly agentTitle?: string;
	readonly resumeOptions: "summary" | "both" | "remember";
	resume(choice: ResumeChoice, always: boolean, onChanged?: () => void): void;
	readonly terminalEpoch?: string;
	/** This window's answers to the whole ask, where the Host takes them. */
	readonly answering?: NativeAgentQuestionAnswering;
	pick(question: number, option: number, multiSelect: boolean): void;
	write(question: number, words: string, multiSelect: boolean): void;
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
	const { backend, answering } = useNativeAgentQuestionAnswering(agent, runtime);
	const requests = nativeAgentRequests(
		runtime,
		requestAnswer,
		backend,
		answering,
	);
	const { approval, question, answerable, answer, stage } = requests;
	const terminalEpoch = runtime?.terminalEpoch;
	const agentTitle = useAgentTitle(requests.resumeChoice ? agent : undefined);
	const backendProfileId = managedBackendProfileId(agent);
	const resumeOptions = useBackendCompatibilityStore(({ profiles }) => {
		const profile = requests.resumeChoice && profiles.find(({ id }) => id === backendProfileId);
		if (!profile?.offersResumeChoice) return "summary";
		return backendProfileId === LOCAL_BACKEND_PROFILE && profile.remembersResumeChoice ? "remember" : "both";
	});
	// The attention the agent waits on when a refusal comes back.
	const waitsOn = useRef<string>(undefined);
	useEffect(() => {
		waitsOn.current = runtime?.attentionId;
	}, [runtime?.attentionId]);
	// What was given for the question shown, and never for one before it.
	const given =
		answering &&
		answering.terminalEpoch === terminalEpoch &&
		answering.question.attentionId === question?.attentionId
			? answering
			: undefined;
	const sendAnswer = async (
		attentionId: string,
		send: (target: {
			agentId: string;
			backendProfileId: string;
			expectedTerminalEpoch: string;
		}) => Promise<unknown>,
		onChanged?: () => void,
	) => {
		if (
			!backendProfileId ||
			!requests.answersHere ||
			answer?.state === "sending" ||
			terminalEpoch === undefined
		) return;
		setRequestAnswer({ attentionId, state: "sending" });
		try {
			await send({
				agentId: agent.id,
				backendProfileId,
				expectedTerminalEpoch: terminalEpoch,
			});
			setRequestAnswer({ attentionId, state: "sent" });
		} catch (cause) {
			const failure = nativeAgentInputFailure(cause);
			setRequestAnswer({ attentionId, state: "failed", failure });
			if (failure.code === "agent_runtime_native_answer_changed") onChanged?.();
		}
	};
	const sendOption = (
		attentionId: string,
		asked: AgentQuestion,
		option: string,
	) =>
		sendAnswer(attentionId, (target) =>
			answerNativeAgentQuestion(target, attentionId, asked.question, option),
		);
	/** The whole ask's answers, once for this window. */
	const sendAnswers = async ({ attentionId, request }: PendingQuestion) => {
		const { byAgent, change } = useAnswerings.getState();
		const held = byAgent.get(agent.id);
		if (
			!backendProfileId ||
			held?.question.attentionId !== attentionId ||
			held.outcome?.state === "sending"
		)
			return;
		const answers = nativeAgentQuestionAnswers(request, held.draft);
		if (!answers) return;
		const became = (outcome: NativeAgentQuestionAnswering["outcome"]) =>
			change(agent.id, attentionId, () => ({ outcome }));
		became({ state: "sending" });
		try {
			await answerNativeAgentQuestions(
				{
					agentId: agent.id,
					backendProfileId,
					expectedTerminalEpoch: held.terminalEpoch,
				},
				attentionId,
				answers,
			);
			became({ state: "sent", atMs: Date.now() });
		} catch (cause) {
			if (dureBackendCapabilityMissing(cause, ANSWER_QUESTIONS_CAPABILITY)) {
				// Nothing was sent: the question is answered as before.
				change(agent.id, attentionId, () => ({
					outcome: undefined,
					olderBackend: true,
				}));
				const asked = answerableQuestion(request);
				const [option] = answers[0]?.ownWords ? [] : (answers[0]?.labels ?? []);
				if (asked && option) await sendOption(attentionId, asked, option);
				return;
			}
			const failure = nativeAgentInputFailure(cause);
			became(
				nativeAgentQuestionAnsweredFirst(
					failure,
					waitsOn.current === attentionId,
				)
					? { state: "answered", atMs: Date.now() }
					: { state: "failed", failure },
			);
		}
	};
	const { change } = useAnswerings.getState();
	const redraft = (
		next: (draft: NativeAgentQuestionDraft) => NativeAgentQuestionDraft,
	) => {
		if (!question || !(stage === "open" || answerable)) return;
		change(agent.id, question.attentionId, ({ draft }) => ({
			draft: next(draft),
		}));
	};
	return {
		...requests,
		agentId: agent.id,
		agentTitle,
		resumeOptions,
		resume: (choice, always, onChanged) => {
			if (!requests.resumeChoice) return;
			const { attentionId } = requests.resumeChoice;
			const option = resumeOption(choice, always);
			void sendAnswer(
				attentionId,
				(target) => answerNativeAgentQuestion(
					target, attentionId, RESUME_QUESTION, option,
					...(always ? [{ rememberResume: true }] : []),
				),
				onChanged,
			);
		},
		...(given ? { answering: given } : {}),
		pick: (index, option, multiSelect) =>
			redraft((draft) => withOption(draft, index, option, multiSelect)),
		write: (index, words, multiSelect) =>
			redraft((draft) => withOwnWords(draft, index, words, multiSelect)),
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
			if (question && stage === "open") void sendAnswers(question);
			const option = answerable && nativeAgentQuestionOption(answerable, value);
			if (!question || !answerable || !option) return;
			void sendOption(question.attentionId, answerable, option);
		},
	};
}

interface RequestCardProps {
	requests: NativeAgentRequestsView;
	/** Shows the terminal itself, for what the card cannot answer; absent
	 * where no terminal can be shown from here. */
	onContinueInTerminal?: () => void;
	className?: string;
}

function ResumeChoiceCard({
	requests,
	onContinueInTerminal,
	className,
}: RequestCardProps) {
	const { resumeOptions, answersHere } = requests;
	const { held, answers, pressHandlers } = useHeldAnswers(undefined, [answersHere, resumeOptions]);
	const [always, setAlways] = useState(false);
	const sending = requests.answer?.state === "sending";
	// A late refusal belongs only to the card that sent the answer.
	const actions = useRef<HTMLDivElement>(null);
	const openIfHere = () => {
		if (actions.current) onContinueInTerminal?.();
	};
	return (
		<ChatAlert {...pressHandlers} tone="neutral" role="status" className={className} data-slot="resume-choice">
			{t("agents.resumeChoice.message", {
				agent: requests.agentTitle ?? requests.agentId,
				provider: PROVIDERS.claude.label,
			})}
			{requests.answer?.failure && (
				<div role="alert" className="mt-2">
					<ActionErrorText presentation={presentNativeAgentAnswerError(requests.answer.failure)} />
				</div>
			)}
			<div ref={actions} className="mt-2 flex flex-wrap gap-2">
				{answersHere && (["summary", "full"] as const).map((choice) =>
					choice === "full" && resumeOptions === "summary" ? null : <Button
						key={choice}
						type="button"
						size="sm"
						variant="outline"
						aria-disabled={held || undefined}
						disabled={sending}
						onClick={(event) => {
							if (answers(event)) requests.resume(choice, always, openIfHere);
						}}
					>
						{t(choice === "full" ? "agents.resumeChoice.full" : "agents.resumeChoice.summary")}
					</Button>,
				)}
				{onContinueInTerminal && (
					<Button type="button" size="sm" variant="outline" onClick={onContinueInTerminal}>
						{t("agents.resumeChoice.terminal")}
					</Button>
				)}
			</div>
			{answersHere && resumeOptions === "remember" && (
				<label className="mt-2 flex items-baseline gap-2 text-xs text-muted-foreground">
					<input
						type="checkbox"
						checked={always}
						disabled={sending || held}
						onChange={(event) => setAlways(event.target.checked)}
					/>
					{t("agents.resumeChoice.always", { provider: PROVIDERS.claude.label })}
				</label>
			)}
		</ChatAlert>
	);
}

/** The card of the approval or question a native agent waits on, the same
 * on every surface that shows it: what it asks, what it leaves to the
 * terminal, and its answers, or where it is answered when not here. */
export function NativeAgentRequestCards({
	requests,
	onContinueInTerminal,
	className,
}: RequestCardProps) {
	const { approval, question, answerable, answer, stage, terminalEpoch } =
		requests;
	if (terminalEpoch === undefined) return null;
	if (requests.resumeChoice) {
		return (
			<ResumeChoiceCard
				key={JSON.stringify([requests.agentId, terminalEpoch, requests.resumeChoice.attentionId, requests.resumeOptions])}
				requests={requests}
				onContinueInTerminal={onContinueInTerminal}
				className={className}
			/>
		);
	}
	if (!approval && !question) return null;
	const place = { agentId: requests.agentId, terminalEpoch };
	const busy = answer?.state === "sending" || stage === "sending";
	const { draft, outcome } = requests.answering ?? {};
	const failed = answer?.state === "failed" ? answer : outcome;
	const answerError =
		failed?.state === "failed" && failed.failure
			? presentNativeAgentAnswerError(failed.failure)
			: undefined;
	// Why the last answer did not land, or where the request is answered.
	const notice = (inTerminal: string) =>
		stage === "sent" ? undefined : stage === "answered" ? (
			<p className="leading-4 text-foreground">
				{t("agents.nativeChat.question.notSent")}
			</p>
		) : requests.answersInTerminal && stage !== "failed" ? (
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
					answersElsewhere={requests.answersInTerminal}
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
						pending={nativeAgentQuestionCardRequest(
							question,
							place,
							answerable !== undefined,
						)}
						busy={busy}
						onAnswer={requests.answerQuestion}
						answersElsewhere={
							!answerable && (!stage || (stage === "terminal" && !draft))
						}
						questionDeclinable={false}
						questionDraft={
							(stage === "open" || draft) && {
								selections: draft?.selections ?? {},
								otherAnswers: draft?.ownWords ?? {},
								pick: requests.pick,
								write: requests.write,
							}
						}
						questionSettled={
							stage !== undefined && stage !== "open" && stage !== "sending"
						}
						settledHeading={
							stage === "sent" || stage === "answered"
								? t(`agents.nativeChat.question.${stage}`)
								: undefined
						}
						notice={notice(
							stage === "not_taken"
								? "agents.nativeChat.question.notTaken"
								: "agents.nativeChat.question.inTerminal",
						)}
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
