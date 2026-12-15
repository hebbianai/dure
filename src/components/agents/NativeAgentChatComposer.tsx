import { SquareTerminal } from "lucide-react";
import { type ReactNode, useEffect, useId, useState } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { AgentPendingRequestCard } from "@/components/agents/chat/AgentPendingRequestCard";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import {
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { NativeAgentRehostNotice } from "@/components/agents/NativeAgentRehostNotice";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentInputWhileWorking } from "@/components/agents/useNativeAgentInputWhileWorking";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { Button } from "@/components/ui/button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	approvalShown,
	approvalUnshown,
	pendingApproval,
} from "@/lib/agents/approvalRequest";
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { useBackendFailureContext } from "@/lib/agents/chat/backendFailure";
import {
	nativeAgentApprovalCardRequest,
	nativeAgentApprovalChoice,
	nativeAgentApprovalDecisions,
	presentNativeAgentApprovalError,
} from "@/lib/agents/chat/nativeAgentApproval";
import {
	nativeAgentChatDraftIdentity,
	nativeAgentChatPendingAfterSend,
	nativeAgentChatSeenUnconfirmed,
	nativeAgentPromptBackendProfileId,
} from "@/lib/agents/chat/nativeAgentChat";
import {
	nativeAgentChatComposerReason,
	nativeAgentChatComposerState,
} from "@/lib/agents/chat/nativeAgentComposer";
import {
	nativeAgentDraftAfterSend,
	nativeAgentPromptText,
} from "@/lib/agents/chat/nativeAgentDraft";
import { nativeAgentQuestionCardRequest } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { pendingQuestion } from "@/lib/agents/questionRequest";
import {
	nativeAgentInputFailure,
	nativeAgentInputFailureOver,
	nativeAgentInputMayHaveBeenWritten,
	presentNativeAgentInputFailure,
} from "@/lib/agents/chat/nativeAgentInputFailure";
import {
	describeExternalFileDropError,
	preparedFilePaths,
} from "@/lib/files/externalFileDrop";
import { saveTerminalSessionAttachments } from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import {
	answerNativeAgentApproval,
	sendNativeAgentPrompt,
} from "@/lib/ipc/dureAgentNativeInput";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { managedAgentBuildRehostSource } from "@/lib/sessions/managed/managedBuildRehostAuthority";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import type { Agent } from "@/types";

/** The shared composer of a native terminal Agent's conversation, on the
 * Host's prompt path: a prompt is written to the runtime's terminal
 * generation at an idle prompt, or during a turn when the provider's prompt
 * takes typed input then (the conversation shows it queued until the agent
 * takes it up), and an approval whose provider said what it asks shows as the
 * shared pending-request card, answered through the Host's attention
 * response. A question whose provider said what it asks shows on that card
 * too, and is answered in the terminal. Everything else waits with its reason
 * and the way to the terminal, and a turn that only a Host on the current
 * build would take a message during offers that rehost through the agent's
 * pane. Images pasted
 * and files dropped in attach as in every chat composer
 * (usePromptAttachments); a send saves them where the session's program
 * reads them, as a paste into its terminal does, and the prompt references
 * them (nativeAgentPromptText). The caller
 * owns the runtime-owned state (`chat`), so a sent prompt outlives this
 * composer; the draft lives in the shared chat draft store. */
export function NativeAgentChatComposer({
	agent,
	runtime,
	state,
	chat,
	notices,
	paneId,
	onContinueInTerminal,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** What the conversation above has to say, shown before the composer's
	 * own notices. */
	notices?: ReactNode;
	/** The pane that presents this agent in this window, through which the
	 * composer can rehost it; absent where it has none. */
	paneId?: string;
	/** Shows the terminal itself, for what the conversation cannot answer;
	 * absent where no terminal can be shown from here. */
	onContinueInTerminal?: () => void;
}) {
	const reasonId = useId();
	const terminalEpoch = runtime.terminalEpoch;
	const count = runtime.turnCompletedCount;
	const {
		snapshot,
		pending,
		livePending,
		setPending,
		sendError,
		setSendError,
		sending,
		setSending,
		approvalAnswer,
		setApprovalAnswer,
	} = chat;
	const chatDraft = useAgentChatDraft(nativeAgentChatDraftIdentity(agent));
	const inputWhileWorking = useNativeAgentInputWhileWorking(agent);
	const draft = chatDraft.draft.text;
	const sessionBinding = isHmuxPaneBinding(agent.runtimeBinding)
		? agent.runtimeBinding
		: undefined;
	const [attachmentError, setAttachmentError] = useState<string>();
	const attachments = usePromptAttachments({
		attachments: chatDraft.draft.attachments,
		setAttachments: chatDraft.setAttachments,
		// Files are saved for one terminal generation: a capture still reading
		// when a send starts, the draft moves or the generation ends is dropped.
		scope:
			sessionBinding && !sending && !chatDraft.moving
				? `${agent.id}:${terminalEpoch}:${chatDraft.epoch}`
				: null,
		imageName: (ext) => `pasted-image.${ext}`,
		onText: (text) => chatDraft.setText((current) => current + text),
		onError: setAttachmentError,
		onAttach: () => setAttachmentError(undefined),
		onReadyToSubmit: () => void submit(),
	});

	// A send that came back unconfirmed kept its draft; once the prompt is
	// seen the draft goes, so Send cannot queue it a second time.
	const seenUnconfirmed = nativeAgentChatSeenUnconfirmed(pending);
	useEffect(() => {
		if (seenUnconfirmed === undefined) return;
		chatDraft.updateDraft((current) =>
			nativeAgentDraftAfterSend(current, seenUnconfirmed.draft),
		);
		setPending(
			pending.map((prompt) =>
				prompt === seenUnconfirmed ? { ...prompt, unconfirmed: false } : prompt,
			),
		);
	}, [seenUnconfirmed]);

	const approval = pendingApproval(runtime);
	const showsApproval = approvalShown(approval, approvalAnswer);
	const answersHere = showsApproval && approval.request.choices.length > 0;
	const question = pendingQuestion(runtime);
	// The card then says so and leads there; the composer need not repeat it.
	const answersInTerminal = (showsApproval && !answersHere) || !!question;
	const cardPlace = { agentId: agent.id, terminalEpoch };
	// What the card leaves to the terminal, said beside its answers in plain
	// words: the way there is the control row's, right under the card.
	const unshown = showsApproval ? approvalUnshown(approval.request) : undefined;
	const approvalAnswerHere =
		approval && approvalAnswer?.attentionId === approval.attentionId
			? approvalAnswer
			: undefined;
	const approvalError =
		approvalAnswerHere?.state === "failed" && approvalAnswerHere.failure
			? presentNativeAgentApprovalError(approvalAnswerHere.failure)
			: undefined;
	const composer = nativeAgentChatComposerState({
		runtime,
		state,
		sending,
		pending: livePending,
		inputWhileWorking,
		approvalShown: answersHere,
	});
	const reason = nativeAgentChatComposerReason(composer);
	const rehostSource = managedAgentBuildRehostSource(agent);
	// The reason heads the box with its remedy where the remedy can be
	// asked for here; otherwise it is the control row's one quiet line.
	const rehostOffer =
		reason?.remedy === "rehost" && rehostSource && paneId
			? { source: rehostSource, paneId }
			: undefined;
	const backendProfileId = nativeAgentPromptBackendProfileId(agent);
	const backend = useBackendFailureContext(backendProfileId, sendError?.atMs);
	// A send the backend failed is over once the backend answers again.
	const sendErrorOver =
		sendError !== undefined && nativeAgentInputFailureOver(sendError, backend);
	useEffect(() => {
		if (sendErrorOver) setSendError(undefined);
	}, [sendErrorOver, setSendError]);
	const error =
		sendError && !sendErrorOver
			? presentNativeAgentInputFailure(sendError, backend.older)
			: undefined;
	const sendable =
		composer.kind === "ready" &&
		!chatDraft.moving &&
		(draft.trim() !== "" || attachments.attachments.length > 0);

	// The prompt a send writes for the draft it takes: its files saved first
	// where the session's program reads them and the conversation can show
	// them, routed as a paste into its terminal is.
	const promptFor = async (sent: AgentChatDraft) => {
		if (sent.attachments.length === 0) return sent.text;
		if (!sessionBinding) throw new Error("session_file_session_unavailable");
		const paths = preparedFilePaths(
			await saveTerminalSessionAttachments(sessionBinding, terminalEpoch, [
				...sent.attachments,
			]),
			sent.attachments.length,
		);
		return nativeAgentPromptText(sent.text, paths);
	};

	// Drafting is always open; only submission waits for a prompt that takes
	// it. The draft is read-only for the short in-flight send so the text that
	// clears on success is exactly the text that was written.
	const submit = async () => {
		// A paste still being read joins the send once it lands.
		if (attachments.deferSubmit()) return;
		const taken = chatDraft.draft;
		if (
			composer.kind !== "ready" ||
			chatDraft.moving ||
			!chatDraft.mayEdit() ||
			(!taken.text.trim() && taken.attachments.length === 0)
		) {
			return;
		}
		setSendError(undefined);
		setAttachmentError(undefined);
		setSending(true);
		let text: string;
		try {
			text = await promptFor(taken);
		} catch (cause) {
			setAttachmentError(describeExternalFileDropError(cause, t));
			setSending(undefined);
			return;
		}
		const sent = {
			text,
			draft: taken,
			sentAtMs: Date.now(),
			turnCompletedCountBefore: count,
			whileWorking: composer.whileWorking === true,
		};
		const renderedRevision = runtime.revision;
		try {
			const receipt = await sendNativeAgentPrompt(
				{
					agentId: agent.id,
					backendProfileId,
					expectedTerminalEpoch: terminalEpoch,
				},
				text,
			);
			// The Host may have admitted it at another state than the one
			// shown: a turn that started meanwhile queues it too.
			setPending(
				nativeAgentChatPendingAfterSend(livePending, snapshot, {
					...sent,
					whileWorking:
						sent.whileWorking ||
						(receipt.admittedRevision !== undefined &&
							receipt.admittedRevision !== renderedRevision),
				}),
			);
			chatDraft.updateDraft((current) =>
				nativeAgentDraftAfterSend(current, taken),
			);
		} catch (cause) {
			const failure = nativeAgentInputFailure(cause);
			setSendError(failure);
			if (nativeAgentInputMayHaveBeenWritten(failure)) {
				setPending(
					nativeAgentChatPendingAfterSend(livePending, snapshot, {
						...sent,
						unconfirmed: true,
					}),
				);
			}
		} finally {
			setSending(undefined);
		}
	};

	// One answer per approval: the Host refuses a second one anyway, and the
	// card stays answerable after a failure only to say why and offer the
	// terminal.
	const answer = async (value: unknown) => {
		if (!approval || approvalAnswerHere?.state === "sending") return;
		const choice = nativeAgentApprovalChoice(approval.request, value);
		if (!choice) return;
		const { attentionId } = approval;
		setApprovalAnswer({ attentionId, state: "sending" });
		try {
			await answerNativeAgentApproval(
				{
					agentId: agent.id,
					backendProfileId,
					expectedTerminalEpoch: terminalEpoch,
				},
				attentionId,
				choice,
				// "Always allow" names the rule its card showed.
				...(choice === "approve_always"
					? [{ alwaysRule: approval.request.alwaysRule }]
					: []),
			);
			setApprovalAnswer({ attentionId, state: "sent" });
		} catch (cause) {
			setApprovalAnswer({
				attentionId,
				state: "failed",
				failure: nativeAgentInputFailure(cause),
			});
		}
	};

	return (
		<ChatComposerShell
			onSubmit={() => void submit()}
			notices={
				<>
					{showsApproval && (
						<div className="mb-2">
							<AgentPendingRequestCard
								pending={nativeAgentApprovalCardRequest(approval, cardPlace)}
								permissionDecisions={nativeAgentApprovalDecisions(
									approval.request,
								)}
								alwaysRule={approval.request.alwaysRule}
								busy={approvalAnswerHere?.state === "sending"}
								onAnswer={(value) => void answer(value)}
								aside={
									unshown &&
									t(`agents.nativeChat.approval.unshown.${unshown}`)
								}
								notice={
									answersInTerminal ? (
										<AnswerInTerminal
											message={t("agents.nativeChat.approval.inTerminal")}
											onContinueInTerminal={onContinueInTerminal}
										/>
									) : (
										approvalError && (
											<ChatAlert className="items-center" role="alert">
												<ActionErrorText presentation={approvalError} />
												{onContinueInTerminal && (
													<Button
														type="button"
														variant="ghost"
														size="xs"
														onClick={onContinueInTerminal}
													>
														{t("agents.nativeChat.approval.openTerminal")}
													</Button>
												)}
											</ChatAlert>
										)
									)
								}
							/>
						</div>
					)}
					{question && (
						<div className="mb-2">
							<AgentPendingRequestCard
								pending={nativeAgentQuestionCardRequest(question, cardPlace)}
								busy={false}
								onAnswer={() => {}}
								answersElsewhere
								notice={
									<AnswerInTerminal
										message={t("agents.nativeChat.question.inTerminal")}
										onContinueInTerminal={onContinueInTerminal}
									/>
								}
							/>
						</div>
					)}
					{notices}
					{error && (
						<ChatAlert
							className="mb-2 items-center"
							role="alert"
							action={
								error.retry && (
									<Button
										type="button"
										size="xs"
										variant="outline"
										disabled={!sendable}
										onClick={() => void submit()}
									>
										{t("common.retry")}
									</Button>
								)
							}
						>
							<ActionErrorText presentation={error} />
						</ChatAlert>
					)}
				</>
			}
			header={
				<>
					{reason && rehostOffer && (
						<NativeAgentRehostNotice
							id={reasonId}
							message={reason.text}
							{...rehostOffer}
						/>
					)}
					<ChatComposerAttachments
						attachments={attachments.attachments}
						error={attachmentError}
						onRemove={(index) => {
							setAttachmentError(undefined);
							attachments.remove(index);
						}}
					/>
				</>
			}
			input={{
				...attachments.inputProps,
				value: draft,
				onValueChange: (value) => {
					setAttachmentError(undefined);
					chatDraft.setText(value);
				},
				readOnly: sending || chatDraft.moving,
				"aria-describedby":
					reason && !answersInTerminal ? reasonId : undefined,
			}}
			controls={
				<>
					{onContinueInTerminal && !answersInTerminal && (
						<ToolbarControl
							label={t("agents.finalResponse.continueInTerminal")}
							icon={<SquareTerminal aria-hidden="true" className="size-3.5" />}
							onClick={onContinueInTerminal}
						/>
					)}
					{reason && !rehostOffer && !answersInTerminal && (
						<TextShimmer
							id={reasonId}
							role="status"
							// The transcript shows a working agent's one live line;
							// here only a send in flight moves.
							active={
								composer.kind === "disabled" &&
								composer.reason === "sending"
							}
							className="min-w-0 flex-1 truncate pl-1 text-[0.85em] text-muted-foreground"
						>
							{reason.text}
						</TextShimmer>
					)}
				</>
			}
			action={<ChatComposerSendButton disabled={!sendable} />}
		/>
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
					{t("agents.nativeChat.approval.openTerminal")}
				</Button>
			)}
		</div>
	);
}
