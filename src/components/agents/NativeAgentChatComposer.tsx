import { NativeAgentLoad } from "@/components/agents/chat/AgentLoadLine";
import { nativeAgentPromptBackendProfileId } from "@/lib/agents/chat/nativeAgentChat";
import { SquareTerminal } from "lucide-react";
import { type ReactNode, useId, useRef } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import {
	ChatComposerReason,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { NativeAgentLaunchControls } from "@/components/agents/NativeAgentLaunchControls";
import { NativeAgentRehostNotice } from "@/components/agents/NativeAgentRehostNotice";
import {
	NativeAgentRequestCards,
	useNativeAgentRequests,
} from "@/components/agents/NativeAgentRequestCards";
import { StartCurrentBackend } from "@/components/agents/StartCurrentBackend";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentPromptSend } from "@/components/agents/useNativeAgentPromptSend";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useDraftAttachmentPictures } from "@/components/files/useDraftAttachmentPictures";
import { Button } from "@/components/ui/button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { AgentRehostSurface } from "@/lib/workspace/window/agentSessionWindowRehost";
import type { Agent } from "@/types";

/** The shared composer of a native terminal Agent's conversation, on the
 * Host's prompt path: a prompt is written to the runtime's terminal
 * generation at an idle prompt, or during a turn when the provider's prompt
 * takes typed input then (the conversation shows it queued until the agent
 * takes it up), and an approval or question whose provider said what it asks
 * shows as the shared pending-request card, answered through the Host's
 * attention response while the Host would take it there, and else in the
 * terminal. Everything else waits with its reason
 * and the way to the terminal, and a turn that only a Host on the current
 * build would take a message during offers that rehost through the agent's
 * pane. Files pasted
 * or dropped in attach as in every chat composer
 * (usePromptAttachments); a send saves them where the session's program
 * reads them, as a paste into its terminal does, and the prompt references
 * them (nativeAgentPromptText). The launch pills of the pane that owns the
 * agent's launch selection sit in its control row, as in every chat
 * composer; where they don't reach, their place says they are in the
 * agent's pane and opens it. The caller
 * owns the runtime-owned state (`chat`), so a sent prompt outlives this
 * composer; the draft lives in the shared chat draft store. The send itself,
 * with its gate and what it notes of a sent prompt, is
 * `useNativeAgentPromptSend`. */
export function NativeAgentChatComposer({
	agent,
	runtime,
	state,
	chat,
	notices,
	rehost,
	launchSelection,
	onContinueInTerminal,
	placeholder,
	ariaLabel,
	hint,
	hideRequestCards = false,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** What the conversation above has to say, shown before the composer's
	 * own notices. */
	notices?: ReactNode;
	/** The source pane's update strip, where it can be reached. */
	rehost?: AgentRehostSurface;
	/** The launch selection of the pane that owns the agent's runtime, which
	 * runs its commands; absent where none is offered. The view gives way to
	 * the terminal while a runtime transition it knows of runs, so the pills
	 * here lock only for a pending account switch. A busy owner refuses a pick
	 * it can't run, as it does from the toolbar. */
	launchSelection?: AgentLaunchSelectionSurface;
	/** Shows the terminal itself, for what the conversation cannot answer;
	 * absent where no terminal can be shown from here. */
	onContinueInTerminal?: () => void;
	/** Optional placeholder override, used where the composer sits beside
	 * another conversation box. */
	placeholder?: string;
	/** Optional accessible name override so assistive technology distinguishes
	 * this box from an adjacent conversation box even after text is typed. */
	ariaLabel?: string;
	/** Optional quiet helper line above the composer explaining where messages go. */
	hint?: string;
	/** Suppresses the inline request card when the host surface pins that same
	 * answerable card at the top of the panel. */
	hideRequestCards?: boolean;
}) {
	const field = useRef<HTMLTextAreaElement>(null);
	const reasonId = useId();
	const hintId = useId();
	// The approval or question the agent waits on, shown until this chat's
	// answer to it reached the terminal, on the card every surface shows.
	const requests = useNativeAgentRequests(agent, runtime, chat);
	// A request only the terminal answers, or one that is answered: the card
	// says so, so the composer need not repeat it.
	const { answersHere, answersInTerminal, stage } = requests;
	const requestSaysMore =
		answersInTerminal || stage === "sent" || stage === "answered";
	const send = useNativeAgentPromptSend({
		agent,
		runtime,
		state,
		chat,
		requestAnswersHere: answersHere,
	});
	const {
		chatDraft,
		sessionBinding,
		terminalEpoch,
		sending,
		composer,
		reason,
		error,
		current,
		attachmentError,
		setAttachmentError,
		canSend,
		empty,
	} = send;
	const draft = chatDraft.draft.text;
	const draftKey = `${agent.id}:${terminalEpoch}:${chatDraft.epoch}`;
	const attachments = usePromptAttachments({
		attachments: chatDraft.draft.attachments,
		setAttachments: chatDraft.setAttachments,
		// Files are saved for one terminal generation: a capture still reading
		// when a send starts, the draft moves or the generation ends is dropped.
		scope:
			sessionBinding && !sending && !chatDraft.moving
				? draftKey
				: null,
		onError: setAttachmentError,
		onAttach: () => setAttachmentError(undefined),
		onReadyToSubmit: () => void submit(),
	});
	const pictureOf = useDraftAttachmentPictures(attachments.attachments);
	// The reason heads the box with its remedy where the remedy can be
	// asked for here; otherwise it is the control row's one quiet line.
	const rehostStrip = reason?.remedy === "rehost" && rehost;

	const submit = async () => {
		// A paste still being read joins the send once it lands.
		if (attachments.deferSubmit()) return;
		await send.submit();
	};

	return (
		<ChatComposerShell
			key={draftKey}
			holdSubmit={attachments.holdSubmit}
			onSubmit={() => void submit()}
			notices={
				<>
					{!hideRequestCards && (
						<NativeAgentRequestCards
							requests={requests}
							onContinueInTerminal={onContinueInTerminal}
							className="mb-2"
						/>
					)}
					{notices}
					<NativeAgentLoad
						agent={agent}
						runtime={runtime}
						profile={nativeAgentPromptBackendProfileId(agent)}
						disabled={sending || chatDraft.moving}
					/>
					{error && (
						<ChatAlert
							className="mb-2 items-center"
							tone={current.started || error.over ? "neutral" : "destructive"}
							role="alert"
							action={
								// What the backend could not take is sent again; for the
								// rest the terminal shows what holds it and takes the words.
								!error.retry ? (
									onContinueInTerminal && !answersInTerminal && (
										<Button type="button" size="xs" variant="outline" onClick={onContinueInTerminal}>
											{t("agents.nativeChat.answer.openTerminal")}
										</Button>
									)
								) : (current.app ? (
									<StartCurrentBackend
										app={current.app}
										starting={current.starting}
										updatingData={current.updatingData}
										inTheWay={current.inTheWay}
										onStart={current.start}
									/>
								) : (
									<Button
										type="button"
										size="xs"
										variant="outline"
										disabled={!canSend || empty}
										onClick={() => field.current?.form?.requestSubmit()}
									>
										{t("common.retry")}
									</Button>
								))
							}
						>
							<ActionErrorText presentation={current.notice ?? error} />
						</ChatAlert>
					)}
					{hint && (
						<p
							id={hintId}
							data-slot="composer-hint"
							className="m-0 mb-1 px-1 text-[11px] leading-4 text-muted-foreground"
						>
							{hint}
						</p>
					)}
				</>
			}
			header={
				<>
					{reason && rehostStrip && (
						<NativeAgentRehostNotice
							id={reasonId}
							message={reason.text}
							surface={rehostStrip}
						/>
					)}
					<ChatComposerAttachments
						attachments={attachments.attachments}
						error={attachmentError}
						pictureOf={pictureOf}
						onRemove={(index) => {
							setAttachmentError(undefined);
							attachments.remove(index);
						}}
					/>
				</>
			}
			input={{
				ref: field,
				...attachments.inputProps,
				value: draft,
				...(placeholder ? { placeholder } : {}),
				...(ariaLabel ? { "aria-label": ariaLabel } : {}),
				onValueChange: (value) => {
					setAttachmentError(undefined);
					chatDraft.setText(value);
				},
				readOnly: sending || chatDraft.moving,
				"aria-describedby":
					[
						reason && !requestSaysMore ? reasonId : undefined,
						hint ? hintId : undefined,
					]
						.filter(Boolean)
						.join(" ") || undefined,
			}}
			controls={
				<>
					{launchSelection && (
						<NativeAgentLaunchControls
							agent={agent}
							surface={launchSelection}
						/>
					)}
					{onContinueInTerminal && !answersInTerminal && (
						<ToolbarControl
							label={t("agents.finalResponse.continueInTerminal")}
							icon={<SquareTerminal aria-hidden="true" className="size-3.5" />}
							onClick={onContinueInTerminal}
						/>
					)}
					{reason && !rehostStrip && !requestSaysMore && (
						<ChatComposerReason
							id={reasonId}
							// The transcript shows a working agent's one live line;
							// here only a send in flight moves.
							active={
								composer.kind === "disabled" &&
								composer.reason === "sending"
							}
						>
							{reason.text}
						</ChatComposerReason>
					)}
				</>
			}
			action={<ChatComposerSendButton disabled={!canSend} empty={empty} />}
		/>
	);
}
