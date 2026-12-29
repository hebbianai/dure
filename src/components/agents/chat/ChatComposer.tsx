import { agentChatDraftKey } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { AgentLoadLine } from "@/components/agents/chat/AgentLoadLine";
import type { IDockviewPanelProps } from "dockview-react";
import { CornerUpLeft, Square, X, Zap } from "lucide-react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatProviderExitNotice } from "@/components/agents/chat/ChatProviderExitNotice";
import {
	ChatRuntimeRepairNotice,
	type ChatRuntimeRepairView,
} from "@/components/agents/chat/ChatRuntimeRepairNotice";
import {
	useChatModelPicker,
	useLimitedModel,
} from "@/components/agents/chat/ChatTurnFailureActions";
import {
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { useChatCompaction } from "@/components/team/useAgentNow";
import { Titled } from "@/components/ui/tooltip";
import { useId, useMemo, useRef } from "react";
import { useHeldFor } from "@/components/agents/chat/useHeldFor";
import {
	AgentLaunchSelectionSurfaceControls,
} from "@/components/agents/AgentLaunchSelectionControls";
import { ChatContextUsage } from "@/components/agents/chat/ChatContextUsage";
import { ChatComposerPalette } from "@/components/agents/chat/ChatComposerPalette";
import { QueuedNotice } from "@/components/agents/chat/ChatNotice";
import { useChatComposerSend } from "@/components/agents/chat/useChatComposerSend";
import { useComposerPalette } from "@/components/agents/chat/useComposerPalette";
import { useChatInputLatency } from "@/components/agents/chat/useChatInputLatency";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { useDraftAttachmentPictures } from "@/components/files/useDraftAttachmentPictures";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { usePaneInputFocus } from "@/components/workspace/usePaneInputFocus";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { presentActionError, shownInTranscript } from "@/lib/agents/chat/actionErrorPresentation";
import type { ChatAttachmentTarget } from "@/lib/agents/chat/chatAttachmentTarget";
import type { AgentQueuedInputV1 } from "@/lib/agents/chat/agentConversationTypes";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { restartDetail } from "@/lib/agents/chat/lifecycleRowPresentation";
import {
	QUEUED_WITHOUT_TURN_MS,
	queuedUntilRunning,
} from "@/lib/agents/chat/queuedUntilRunning";
import { latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import {
	type ChatSlashCommand,
	matchSlashCommands,
	slashCommandQuery,
} from "@/lib/agents/chat/slashCommands";
import { t } from "@/lib/i18n";

/** The floating glass composer: session-level error banners, a single-line
 * auto-growing textarea, and a control row below it — launch-selection
 * pickers on the left, send/interrupt on the right. Edits the shared IDE draft.
 * `launchSelection` is the Agent's launch pills: its own in its pane and in
 * Work, the pane's in the large window, which follows them (#2718, #4171).
 * Without them the composer offers no pickers and no `/model`. Attached files are
 * saved at `attachmentTarget`, where the Agent runs, before the message that
 * references them is sent. `runtimeRepair` comes from the surface that owns
 * the Agent's runtime actions, as the pills do. The send itself, with its
 * draft, its rules and what it says of a send that did not go, is
 * `useChatComposerSend`; this component draws it. */
export function ChatComposer({
	session,
	paneApi,
	disabled,
	launchSelection,
	replacing = false,
	onSubmittingChange,
	shimmer = false,
	attachmentTarget,
	onNewConversation,
	runtimeRepair,
	placeholder,
	ariaLabel,
	hint,
}: {
	session: AgentChatSessionView;
	paneApi?: IDockviewPanelProps["api"];
	disabled: boolean;
	launchSelection?: AgentLaunchSelectionSurface;
	/** A switch replaces the runtime. The large window can't tell one from a
	 * pick its runtime takes in place, so there a switch just locks the pills. */
	replacing?: boolean;
	/** Given by the surface that owns `launchSelection`, which holds the picks
	 * a turn holds while a send of this composer is on its way. A composer that
	 * follows a pane holds every pick until its own send is sent. */
	onSubmittingChange?: (submitting: boolean) => void;
	shimmer?: boolean;
	/** Where the Agent runs; this computer where none is given. */
	attachmentTarget?: ChatAttachmentTarget;
	/** The pane's existing "new conversation" control; `/clear` runs it. */
	onNewConversation?: () => void;
	/** A runtime change, such as an account switch, did not start the
	 * session; its Resume. */
	runtimeRepair?: ChatRuntimeRepairView;
	/** Optional placeholder override, used where the composer sits beside
	 * another conversation box. */
	placeholder?: string;
	/** Optional accessible name override so assistive technology distinguishes
	 * this box from an adjacent conversation box even after text is typed. */
	ariaLabel?: string;
	/** Optional quiet helper line above the composer explaining where messages go. */
	hint?: string;
}) {
	const hintId = useId();
	const rows = session.page?.rows;
	const actionError = session.actionError && presentActionError(session.actionError);
	const actionInTranscript = actionError && shownInTranscript(actionError, rows);
	const canInterrupt = session.page?.stops !== false;
	const latestFailure = session.page?.latestFailure;
	const pageFailure = useMemo(
		() => latestTurnFailure(latestFailure, rows),
		[latestFailure, rows],
	);
	const limitedModel = useLimitedModel();
	// The failed turn offers its recoveries in the transcript; the composer
	// keeps its model pill on screen while that failure asks for a model.
	const failureAsksForModel =
		!session.activeTurn &&
		pageFailure !== undefined &&
		(limitedModel !== undefined ||
			presentTurnFailure(pageFailure.reason, pageFailure.cause).recoveries.includes(
				"choose_model",
			));
	const launchControlsPresentation = useAgentLaunchControlsPresentation(
		launchSelection?.presentation,
		{ modelAttention: failureAsksForModel },
	);
	const modelPicker = useChatModelPicker();
	const replacementInFlight = replacing;
	// `/model` opens the composer's model pill, so it exists only while that
	// pill is on screen.
	const modelCommandAvailable =
		launchSelection !== undefined &&
		!replacementInFlight &&
		!launchControlsPresentation.hidden.has("launch-model");
	const {
		draft,
		draftEpoch,
		holdSubmit,
		setDraft,
		mayEditDraft,
		draftMoving,
		attachments,
		removeAttachment,
		attachmentInput,
		attachmentError,
		commandNotice,
		dismissCommandNotice,
		slashCommands,
		providerExit,
		exitedSendRefused,
		exitedSendReturning,
		switchInFlight,
		submissionInFlight,
		uploadingHost,
		gate,
		draftReadOnly,
		submit,
		editsWorkMessage,
		discardWorkMessage,
		workFiles,
		removeWorkFile,
		editQueuedMessage,
		restoreRetryableTurn,
	} = useChatComposerSend({
		session,
		disabled,
		attachmentTarget,
		launchSelection,
		replacing,
		onSubmittingChange,
		onOpenModelPicker: modelCommandAvailable ? modelPicker.open : undefined,
		onNewConversation,
	});
	const composerAttachments = useMemo(
		() => [...workFiles, ...attachments],
		[workFiles, attachments],
	);
	const pictureOf = useDraftAttachmentPictures(composerAttachments);
	const beginInputLatencySample = useChatInputLatency(draft);
	const queuedWithoutTurn = useHeldFor(
		!session.activeTurn && session.queuedMessages.length > 0,
		QUEUED_WITHOUT_TURN_MS,
	);
	const compaction = useChatCompaction(session.draftIdentity);
	const queuedHint = queuedUntilRunning({
		runtimeRepair: !!runtimeRepair,
		providerExit: !!providerExit,
		queuedWithoutTurn: queuedWithoutTurn && !compaction,
	})
		? t("agents.chat.queuedUntilRunning")
		: compaction?.caption ?? t("agents.chat.queuedHint");
	const pendingQueueEdits = session.pendingQueueEdits ?? [];
	const queueRows: readonly Pick<
		AgentQueuedInputV1,
		"clientMessageId" | "preview" | "notice"
	>[] = [
		...pendingQueueEdits,
		...session.queuedMessages.filter(
			(queued) =>
				!pendingQueueEdits.some(
					(edit) => edit.clientMessageId === queued.clientMessageId,
				),
		),
	];

	const inputRef = useRef<HTMLTextAreaElement>(null);
	const inputDisabled = gate.input.kind === "closed" && !draftReadOnly;
	usePaneInputFocus({ paneApi, inputRef, inputReady: !inputDisabled });

	const commandQuery =
		inputDisabled || draftReadOnly || editsWorkMessage ? null : slashCommandQuery(draft);
	const paletteCommands =
		commandQuery === null ? [] : matchSlashCommands(slashCommands, commandQuery);
	const palette = useComposerPalette({
		items: paletteCommands,
		draft,
		onChoose: (command, key) => chooseCommand(command, key === "Tab"),
	});
	const chooseCommand = (command: ChatSlashCommand, complete: boolean) => {
		if (!mayEditDraft()) return;
		// A command that takes arguments completes into the draft first unless
		// its name is already typed out; one that takes none runs at once, as
		// a terminal palette does.
		if (complete || (command.argumentHint && commandQuery !== command.name)) {
			setDraft(`/${command.name} `);
			return;
		}
		void submit(`/${command.name}`);
	};

	return (
		<ChatComposerShell
			key={`${session.draftIdentity.agentId}:${agentChatDraftKey(session.draftIdentity)}:${draftEpoch}`}
			holdSubmit={holdSubmit}
			onSubmit={() => void submit()}
			notices={
				<>
					<AgentLoadLine
						key={JSON.stringify([session.draftIdentity.interactionSessionId, session.page?.binding.providerConversationRef])}
						agentId={session.draftIdentity.agentId}
						profile={session.draftIdentity.backendProfileId}
						provider={session.page?.binding.providerId}
						busy={!!session.activeTurn}
						send={session.activeTurn ? session.queueMessage : session.send}
						disabled={disabled || replacing || session.sending || session.phase !== "ready" || session.reconnecting}
					/>
					{session.error && !session.reconnecting && (
						<ChatAlert className="mb-2 items-center">
							<span className="min-w-0 flex-1">{session.error}</span>
							<Button
								type="button"
								size="xs"
								variant="outline"
								onClick={session.retryConnection}
							>
								{t("common.retry")}
							</Button>
						</ChatAlert>
					)}
					{attachmentError && !shownInTranscript(attachmentError, rows) && (
						<ChatAlert className="mb-2 items-center">
							<ActionErrorText presentation={attachmentError} />
						</ChatAlert>
					)}
					{commandNotice && (
						<ChatAlert tone="warn" className="mb-2 items-center">
							<span className="min-w-0 flex-1">{commandNotice}</span>
							<IconButton
								title={t("common.close")}
								showTooltip={false}
								className="-m-1 shrink-0"
								onClick={dismissCommandNotice}
							>
								<X aria-hidden="true" />
							</IconButton>
						</ChatAlert>
					)}
					{actionError && !exitedSendReturning && (!actionInTranscript || session.retryTurnAvailable) && (
						<ChatAlert className="mb-2 flex-wrap items-center">
							{!actionInTranscript && <ActionErrorText presentation={actionError} />}
							{!session.retryTurnAvailable && (
								<IconButton
									title={t("common.close")}
									showTooltip={false}
									className="-m-1 ml-auto shrink-0 text-destructive hover:text-destructive"
									onClick={() => session.dismissActionError()}
								>
									<X aria-hidden="true" />
								</IconButton>
							)}
							{session.retryTurnAvailable && (
								<div className="ml-auto flex w-full flex-wrap justify-end gap-1 @lg/chat:w-auto">
									<Button
										type="button"
										size="xs"
										variant="outline"
										onClick={() => void session.retryTurn().catch(() => {})}
									>
										{t("agents.chat.retrySend")}
									</Button>
									<Button
										type="button"
										size="xs"
										variant="outline"
										onClick={restoreRetryableTurn}
									>
										{t("agents.chat.editUncertainSend")}
									</Button>
								</div>
							)}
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
					{runtimeRepair ? (
						<ChatRuntimeRepairNotice
							view={runtimeRepair}
							restartReason={restartDetail(providerExit?.reason)}
							disabled={disabled || replacementInFlight}
						/>
					) : (
						providerExit && (
							<ChatProviderExitNotice
								exit={providerExit}
								session={session}
								sendRefused={exitedSendRefused}
								disabled={
									disabled ||
									replacementInFlight ||
									session.phase !== "ready" ||
									session.reconnecting
								}
							/>
						)
					)}
					{queueRows.length > 0 && (
						<div className="flex flex-col gap-1 border-b border-glass-hairline px-1 pt-0.5 pb-1.5">
							{queueRows.map((input) =>
								input.notice ? (
									<QueuedNotice
										key={input.clientMessageId}
										notice={input.notice}
										preview={input.preview}
										onDismiss={() =>
											void session
												.dequeueMessage(input.clientMessageId)
												.catch(() => {})
										}
									/>
								) : (
									<div
										key={input.clientMessageId}
										className="group/queued flex items-baseline gap-1.5 text-[0.92em]"
									>
										<span
											data-selectable
											className="min-w-0 flex-1 truncate text-muted-foreground"
										>
											{input.preview}
										</span>
										{pendingQueueEdits.includes(input) && (
											<span className="shrink-0 text-muted-foreground">
												{t("agents.chat.queuedEditPending")}
											</span>
										)}
										<IconButton
											title={t("agents.chat.queuedEdit")}
											className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
											onClick={() => editQueuedMessage(input.clientMessageId)}
										>
											<CornerUpLeft aria-hidden="true" />
										</IconButton>
										<IconButton
											title={t("agents.chat.queuedRemove")}
											className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
											onClick={() =>
												void session
													.dequeueMessage(input.clientMessageId)
													.catch(() => {})
											}
										>
											<X aria-hidden="true" />
										</IconButton>
									</div>
								),
							)}
							{session.queuedMoreAfter != null && (
								<Button
									type="button"
									size="xs"
									variant="ghost"
									disabled={session.loadingQueued}
									onClick={() => void session.loadMoreQueued().catch(() => {})}
								>
									{t("agents.chat.queuedMore")}
								</Button>
							)}
							{/* The action is an icon control (owner call 2026-08-31 —
							    a sentence-long button dominated the row); its fast
							    tooltip carries the full "interrupt and send now"
							    label, and the hint keeps truncating first. */}
							{session.queuedMessages.length > 0 && (
								<span className="flex items-center justify-between gap-2 text-[0.77em] text-muted-foreground/80">
									<Titled title={queuedHint}>
										<span className={compaction ? "min-w-0 flex-1 break-words" : "min-w-0 flex-1 truncate"}>
											{queuedHint}
										</span>
									</Titled>
									{canInterrupt && session.activeTurn && (
										<ToolbarControl
											label={t("agents.chat.queuedInterruptSend")}
											icon={
												<Zap aria-hidden="true" className="size-3.5 shrink-0" />
											}
											className="shrink-0"
											disabled={session.interrupting}
											onClick={() => void session.interrupt().catch(() => {})}
										/>
									)}
								</span>
							)}
						</div>
					)}
					{editsWorkMessage && (
						<div className="flex items-center gap-1 px-1 pt-0.5 text-[0.85em] text-muted-foreground">
							<span className="min-w-0 flex-1">
								{t("agents.chat.editingWorkMessage")}
							</span>
							{!submissionInFlight && (
								<IconButton
									title={t("agents.chat.queuedRemove")}
									className="size-5"
									onClick={discardWorkMessage}
								>
									<X aria-hidden="true" />
								</IconButton>
							)}
						</div>
					)}
					<ChatComposerAttachments
						attachments={composerAttachments}
						pictureOf={pictureOf}
						// A send keeps its files in the draft until they are saved
						// where the Agent runs; then the message takes them.
						status={
							uploadingHost !== undefined
								? t("agents.chat.attachmentUploading", {
										host: uploadingHost,
									})
								: undefined
						}
						onRemove={
							submissionInFlight
								? undefined
								: (index) => {
										const received = workFiles[index];
										if (received) removeWorkFile(received.path);
										else removeAttachment(index - workFiles.length);
									}
						}
					/>
				</>
			}
			popover={
				palette.open && (
					<ChatComposerPalette
						{...palette.list}
						label={t("agents.chat.commandsLabel")}
						itemKey={(command) => `${command.kind}:${command.name}`}
						onChoose={(command) => chooseCommand(command, false)}
						renderItem={(command) => (
							<>
								<span className="shrink-0 font-mono text-foreground">
									/{command.name}
								</span>
								{command.argumentHint && (
									<span className="shrink-0 font-mono text-muted-foreground">
										{command.argumentHint}
									</span>
								)}
								{command.description && (
									<span className="min-w-0 truncate text-muted-foreground">
										{command.description}
									</span>
								)}
							</>
						)}
					/>
				)
			}
			input={{
				ref: inputRef,
				value: draft,
				...(placeholder ? { placeholder } : {}),
				...(ariaLabel ? { "aria-label": ariaLabel } : {}),
				...(hint ? { "aria-describedby": hintId } : {}),
				onValueChange: (value) => {
					beginInputLatencySample();
					setDraft(value);
					palette.restart();
					if (commandNotice) dismissCommandNotice();
				},
				onKeyDown: palette.onKeyDown,
				...palette.inputAria,
				...attachmentInput,
				disabled: inputDisabled,
				readOnly: draftReadOnly,
			}}
			controls={
				<>
					{launchSelection && !replacementInFlight && (
						<AgentLaunchSelectionSurfaceControls
							surface={launchSelection}
							presentation={launchControlsPresentation}
							modelPickerRequest={modelPicker.request}
							busy={
								disabled ||
								draftMoving ||
								switchInFlight ||
								launchSelection.presentation.busy === true ||
								// A send on its way holds the picks a turn holds; the
								// owner, told of its own composer's send, holds them too.
								(submissionInFlight &&
									(!launchSelection.presentation.nextTurn ||
										!onSubmittingChange))
							}
						/>
					)}
					{replacementInFlight && (
						<TextShimmer
							active={shimmer}
							className="min-w-0 truncate pl-1 text-[0.85em]"
						>
							{t("agents.chat.switching")}
						</TextShimmer>
					)}
				</>
			}
			besideAction={
				<ChatContextUsage session={session} selection={launchSelection?.presentation} />
			}
			action={
				canInterrupt && session.activeTurn ? (
					<Button
						type="button"
						size="icon-sm"
						variant="outline"
						className="rounded-full"
						title={t("agents.chat.interrupt")}
						disabled={disabled || session.interrupting}
						onClick={() => void session.interrupt().catch(() => {})}
					>
						<Square aria-hidden="true" className="fill-current" />
					</Button>
				) : (
					<ChatComposerSendButton
						disabled={gate.send.kind === "closed" && gate.send.reason !== "empty"}
						empty={gate.send.kind === "closed" && gate.send.reason === "empty"}
					/>
				)
			}
		/>
	);
}
