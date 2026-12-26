import { SquareTerminal } from "lucide-react";
import { type ReactNode, useId } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import {
	ChatComposerReason,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { AgentLaunchInPaneControl } from "@/components/agents/AgentLaunchSelectionControls";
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
import { Button } from "@/components/ui/button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { managedAgentBuildRehostSource } from "@/lib/sessions/managed/managedBuildRehostAuthority";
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
	paneId,
	launchSelection,
	onOpenLaunchPane,
	onContinueInTerminal,
	placeholder,
	ariaLabel,
	hideRequestCards = false,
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
	/** The launch selection of the pane that owns the agent's runtime, which
	 * runs its commands; absent where none is offered. The view gives way to
	 * the terminal while a runtime transition it knows of runs, so the pills
	 * here lock only for a pending account switch. A busy owner refuses a pick
	 * it can't run, as it does from the toolbar. */
	launchSelection?: AgentLaunchSelectionSurface;
	/** Where no launch selection reaches this composer, opens the agent's
	 * pane, which has it: the pills' place says they are there. */
	onOpenLaunchPane?: () => void;
	/** Shows the terminal itself, for what the conversation cannot answer;
	 * absent where no terminal can be shown from here. */
	onContinueInTerminal?: () => void;
	/** Optional placeholder override, used where the composer sits beside
	 * another conversation box. */
	placeholder?: string;
	/** Optional accessible name override so assistive technology distinguishes
	 * this box from an adjacent conversation box even after text is typed. */
	ariaLabel?: string;
	/** Suppresses the inline request card when the host surface pins that same
	 * answerable card at the top of the panel. */
	hideRequestCards?: boolean;
}) {
	const reasonId = useId();
	// The approval or question the agent waits on, shown until this chat's
	// answer to it reached the terminal, on the card every surface shows.
	const requests = useNativeAgentRequests(agent, runtime, chat);
	// A request only the terminal answers: the card says so and leads there,
	// so the composer need not repeat it.
	const { answersHere, answersInTerminal } = requests;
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
		sendable,
	} = send;
	const draft = chatDraft.draft.text;
	const attachments = usePromptAttachments({
		attachments: chatDraft.draft.attachments,
		setAttachments: chatDraft.setAttachments,
		// Files are saved for one terminal generation: a capture still reading
		// when a send starts, the draft moves or the generation ends is dropped.
		scope:
			sessionBinding && !sending && !chatDraft.moving
				? `${agent.id}:${terminalEpoch}:${chatDraft.epoch}`
				: null,
		onError: setAttachmentError,
		onAttach: () => setAttachmentError(undefined),
		onReadyToSubmit: () => void submit(),
	});
	const updateAgentId = managedAgentBuildRehostSource(agent);
	// The reason heads the box with its remedy where the remedy can be
	// asked for here; otherwise it is the control row's one quiet line.
	const rehostStrip =
		reason?.remedy === "rehost" && updateAgentId && paneId
			? { agentId: updateAgentId, paneId }
			: undefined;

	const submit = async () => {
		// A paste still being read joins the send once it lands.
		if (attachments.deferSubmit()) return;
		await send.submit();
	};

	return (
		<ChatComposerShell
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
										disabled={!sendable}
										onClick={() => void submit()}
									>
										{t("common.retry")}
									</Button>
								))
							}
						>
							<ActionErrorText presentation={current.notice ?? error} />
						</ChatAlert>
					)}
				</>
			}
			header={
				<>
					{reason && rehostStrip && (
						<NativeAgentRehostNotice
							id={reasonId}
							message={reason.text}
							{...rehostStrip}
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
				...(placeholder ? { placeholder } : {}),
				...(ariaLabel ? { "aria-label": ariaLabel } : {}),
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
					{launchSelection ? (
						<NativeAgentLaunchControls
							agent={agent}
							surface={launchSelection}
						/>
					) : (
						onOpenLaunchPane && (
							<AgentLaunchInPaneControl onOpen={onOpenLaunchPane} />
						)
					)}
					{onContinueInTerminal && !answersInTerminal && (
						<ToolbarControl
							label={t("agents.finalResponse.continueInTerminal")}
							icon={<SquareTerminal aria-hidden="true" className="size-3.5" />}
							onClick={onContinueInTerminal}
						/>
					)}
					{reason && !rehostStrip && !answersInTerminal && (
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
			action={<ChatComposerSendButton disabled={!sendable} />}
		/>
	);
}
