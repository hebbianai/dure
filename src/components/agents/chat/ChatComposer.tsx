import type { IDockviewPanelProps } from "dockview-react";
import { CornerUpLeft, Square, X, Zap } from "lucide-react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatContextIndicator } from "@/components/agents/chat/ChatContextIndicator";
import { ChatProviderExitNotice } from "@/components/agents/chat/ChatProviderExitNotice";
import {
	ChatRuntimeRepairNotice,
	type ChatRuntimeRepairView,
} from "@/components/agents/chat/ChatRuntimeRepairNotice";
import { useChatModelPicker } from "@/components/agents/chat/ChatTurnFailureActions";
import {
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { Titled } from "@/components/ui/tooltip";
import { useEffect, useMemo, useRef, useState } from "react";
import {
	AgentLaunchInPaneControl,
	AgentLaunchSelectionSurfaceControls,
} from "@/components/agents/AgentLaunchSelectionControls";
import { ChatComposerPalette } from "@/components/agents/chat/ChatComposerPalette";
import { QueuedNotice } from "@/components/agents/chat/ChatNotice";
import { useComposerPalette } from "@/components/agents/chat/useComposerPalette";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useChatInputLatency } from "@/components/agents/chat/useChatInputLatency";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { usePaneInputFocus } from "@/components/workspace/usePaneInputFocus";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { createPromptAttachmentSave } from "@/lib/agents/promptAttachmentSave";
import {
	type ActionErrorPresentation,
	presentActionError,
} from "@/lib/agents/chat/actionErrorPresentation";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	type ChatAttachmentTarget,
	presentChatAttachmentFailure,
	sameChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { saveChatSessionAttachments } from "@/lib/files/sessionFileTransfer";
import type { AgentQueuedInputV1 } from "@/lib/agents/chat/agentConversationTypes";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { observedProviderCommands } from "@/lib/agents/chat/observedRuntimeFacts";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import { chatLoginWait } from "@/lib/agents/chat/chatLoginWait";
import {
	type ChatSlashCommand,
	chatSlashCommands,
	type DureChatCommandId,
	matchSlashCommands,
	resolveSlashCommand,
	slashCommandQuery,
} from "@/lib/agents/chat/slashCommands";
import { t } from "@/lib/i18n";
import { track } from "@/lib/ipc/telemetry";
import { useStore } from "@/store";

/** How long queued messages wait with no turn running before they say they
 * wait for the session (#3099). The backend ends one turn and starts the next
 * queued one in two steps, so a healthy Chat can show none between them; it
 * starts the next well within this. */
const QUEUED_WITHOUT_TURN_MS = 5_000;

/** Whether `held` has been true for `ms` without a break. */
function useHeldFor(held: boolean, ms: number): boolean {
	const [elapsed, setElapsed] = useState(false);
	useEffect(() => {
		setElapsed(false);
		if (!held) return;
		const timer = setTimeout(() => setElapsed(true), ms);
		return () => clearTimeout(timer);
	}, [held, ms]);
	return held && elapsed;
}

function submissionAuthority(session: AgentChatSessionView): string | null {
	const binding = session.page?.binding;
	const identity = session.draftIdentity;
	return binding &&
		binding.agentId === identity.agentId &&
		binding.interactionSessionId === identity.interactionSessionId
		? JSON.stringify([
				identity.agentId,
				identity.backendProfileId,
				binding.interactionSessionId,
				binding.timelineEpoch,
				binding.bindingRevision,
				binding.runtime.runtimeGeneration,
				binding.runtime.providerEpoch,
			])
		: null;
}

/** The floating glass composer: session-level error banners, a single-line
 * auto-growing textarea, and a control row below it — launch-selection
 * pickers on the left, send/interrupt on the right. Edits the shared IDE draft.
 * `launchSelection` is the pills of the Agent's pane, which runs every pick:
 * its own there, followed in the large window and the Work view (#2718).
 * Without them the composer offers no pickers and no `/model`, or, given
 * `onOpenLaunchPane`, the way to the pane that has them. Attached files are
 * saved at `attachmentTarget`, where the Agent runs, before the message that
 * references them is sent. `runtimeRepair` comes from the surface that owns
 * the Agent's runtime actions, as the pills do. */
export function ChatComposer({
	session,
	paneApi,
	disabled,
	launchSelection,
	replacing = false,
	onSubmittingChange,
	onOpenLaunchPane,
	shimmer = false,
	attachmentTarget = CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	onNewConversation,
	runtimeRepair,
	placeholder,
	ariaLabel,
}: {
	session: AgentChatSessionView;
	paneApi?: IDockviewPanelProps["api"];
	disabled: boolean;
	launchSelection?: AgentLaunchSelectionSurface;
	/** A switch replaces the runtime: only the pane tells one from a pick
	 * its runtime takes in place, so elsewhere a switch just locks the pills. */
	replacing?: boolean;
	/** Given by the pane that owns `launchSelection`, which holds the picks a
	 * turn holds while a send of this composer is on its way. A composer that
	 * follows the pane holds every pick until its own send is sent. */
	onSubmittingChange?: (submitting: boolean) => void;
	/** Shows the pane that has the pills, offered where none are followed. */
	onOpenLaunchPane?: () => void;
	shimmer?: boolean;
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
}) {
	const identity = session.draftIdentity;
	const chatDraft = useAgentChatDraft(identity);
	const {
		draft: composed,
		moving: draftMoving,
		epoch: draftEpoch,
		mayEdit: mayEditDraft,
		setText: setDraft,
		setAttachments,
	} = chatDraft;
	const draft = composed.text;
	const [attachmentError, setAttachmentError] =
		useState<ActionErrorPresentation | null>(null);
	const rows = session.page?.rows;
	const canInterrupt = session.page?.place?.kind !== "cloud" || session.page.binding.providerId !== "claude";
	const historyFacts = useMemo(() => {
		const page = rows ? { rows } : undefined;
		return { commands: observedProviderCommands(page) };
	}, [rows]);
	const latestFailure = session.page?.latestFailure;
	const pageFailure = useMemo(
		() => latestTurnFailure(latestFailure, rows),
		[latestFailure, rows],
	);
	// The failed turn offers its recoveries in the transcript; the composer
	// keeps its model pill on screen while that failure asks for a model.
	const failureAsksForModel =
		!session.activeTurn &&
		pageFailure !== undefined &&
		presentTurnFailure(pageFailure.reason, pageFailure.cause).recoveries.includes(
			"choose_model",
		);
	const [submittingAuthority, setSubmittingAuthority] = useState<string | null>(
		null,
	);
	const beginInputLatencySample = useChatInputLatency(draft);
	const binding = session.page?.binding;
	const authority = submissionAuthority(session);
	const sessionRef = useRef<AgentChatSessionView | null>(session);
	const authorityRef = useRef<string | null>(authority);
	const attachmentTargetRef = useRef(attachmentTarget);
	const blockedRef = useRef(false);
	const submissionRef = useRef<{ authority: string } | null>(null);
	sessionRef.current = session;
	authorityRef.current = authority;
	attachmentTargetRef.current = attachmentTarget;
	const launchControlsPresentation = useAgentLaunchControlsPresentation(
		launchSelection?.presentation,
		{ modelAttention: failureAsksForModel },
	);
	const modelPicker = useChatModelPicker();
	const [commandNotice, setCommandNotice] = useState<string | null>(null);
	// The switch replaces the provider runtime; until the chat session has
	// reconnected to the replacement, the whole composer treats it as one
	// in-flight operation. One the runtime takes from its next turn replaces
	// nothing (#2718).
	// A pick its runtime takes in place keeps the pills and the draft; until
	// the backend answers, which may be by a restart after all, nothing sends.
	const switchInFlight = launchSelection?.presentation.switching === true;
	const replacementInFlight = replacing;
	const submissionInFlight =
		authority !== null && submittingAuthority === authority;
	const reportSubmitting = useRef(onSubmittingChange);
	reportSubmitting.current = onSubmittingChange;
	useEffect(() => {
		const report = reportSubmitting.current;
		if (!submissionInFlight || !report) return;
		report(true);
		return () => report(false);
	}, [submissionInFlight]);
	// The Host the in-flight send's files are uploading to, by name.
	const [uploadingTo, setUploadingTo] = useState<{
		authority: string;
		host: string;
	} | null>(null);
	const savedAttachmentsRef = useRef<ReturnType<typeof createPromptAttachmentSave> | null>(null);
	if (!savedAttachmentsRef.current) {
		savedAttachmentsRef.current = createPromptAttachmentSave();
	}
	useEffect(() => {
		savedAttachmentsRef.current?.clear();
		return () => savedAttachmentsRef.current?.clear();
	}, [authority]);
	// The conversation shows its provider exited and no Resume relaunched it:
	// nothing is running to receive input, so the composer says so, keeps
	// what is written and offers Resume.
	const runtime = binding?.runtime;
	const providerExit = useMemo(
		() =>
			currentProviderExit({
				page: rows && runtime && { rows, binding: { runtime } },
				providerResume: session.providerResume,
			}),
		[rows, runtime, session.providerResume],
	);
	const activity = useStore(
		(state) =>
			state.structuredAgentRuntimeTiers[identity.backendProfileId]?.[
				identity.agentId
			],
	);
	const loginWait = chatLoginWait(activity, identity.interactionSessionId);
	// A queued message follows the turn that runs. With none, as while the
	// session ended, a runtime change did not start it, or, for a while now,
	// the backend keeps a provider it can't attach to yet, it sends once the
	// session runs again (#3099).
	const queuedWithoutTurn = useHeldFor(
		!session.activeTurn && session.queuedMessages.length > 0,
		QUEUED_WITHOUT_TURN_MS,
	);
	const queuedHint = t(
		runtimeRepair || providerExit || loginWait || queuedWithoutTurn
			? "agents.chat.queuedUntilRunning"
			: "agents.chat.queuedHint",
	);
	const [returnedExitedSendFor, setReturnedExitedSendFor] = useState<
		string | null
	>(null);
	const exitedSendPending =
		providerExit !== undefined &&
		session.retryTurnAvailable &&
		returnedExitedSendFor !== providerExit.itemId;
	// The unconfirmed-delivery banner stays away while that send is due to
	// return or returning; only a failed return shows it, with its error.
	const exitedSendReturning =
		providerExit !== undefined &&
		session.retryTurnAvailable &&
		(exitedSendPending || session.sending);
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
	blockedRef.current = disabled || replacementInFlight || draftMoving;
	const { deferSubmit, attachments, clear: clearAttachments, remove: removeAttachment, inputProps: attachmentInput } = usePromptAttachments({
		attachments: composed.attachments,
		setAttachments,
		scope: disabled || replacementInFlight || draftMoving || !authority ? null : `${authority}:${draftEpoch}`,
		unavailable: attachmentTarget.kind === "unavailable" ? t("agents.chat.attachmentUnavailable") : undefined,
		onError: (message) => setAttachmentError({ message }),
		onAttach: () => setAttachmentError(null),
		onReadyToSubmit: () => { void submit(); },
	});
	useEffect(
		() => () => {
			sessionRef.current = null;
			authorityRef.current = null;
			submissionRef.current = null;
		},
		[],
	);

	// `/model` opens the composer's model pill, so it exists only while that
	// pill is on screen; `/clear` only where the pane offers a new conversation.
	const modelCommandAvailable =
		launchSelection !== undefined &&
		!replacementInFlight &&
		!launchControlsPresentation.hidden.has("launch-model");
	const newConversationAvailable = onNewConversation !== undefined;
	const slashCommands = useMemo(
		() =>
			chatSlashCommands(historyFacts.commands, {
				clear: newConversationAvailable,
				model: modelCommandAvailable,
			}),
		[historyFacts.commands, newConversationAvailable, modelCommandAvailable],
	);

	const runDureCommand = (id: DureChatCommandId) => {
		if (!mayEditDraft()) return;
		setDraft("");
		setCommandNotice(null);
		if (id === "model") modelPicker.open();
		else onNewConversation?.();
	};

	const submit = async (override?: string) => {
		if (override === undefined && deferSubmit()) return;
		const text = override ?? draft;
		if (
			disabled ||
			!mayEditDraft() ||
			switchInFlight ||
			submissionInFlight ||
			session.retryTurnAvailable ||
			(!text.trim() && attachments.length === 0)
		) {
			return;
		}
		// A slash command runs only when this session can run it: Dure's own
		// map to pane controls, the provider's travel as its own input, and an
		// unknown one stays in the draft with a reason instead of being sent.
		const resolution = resolveSlashCommand(text, slashCommands);
		if (resolution.kind === "unknown") {
			setCommandNotice(
				t("agents.chat.commandUnknown", { name: resolution.name }),
			);
			return;
		}
		if (resolution.kind === "command") {
			// The model picker is locked while a turn runs, and a provider
			// command must not be steered into one as plain text.
			const { command } = resolution;
			const waitsForTurn = command.kind === "provider" || command.id === "model";
			if (waitsForTurn && (session.sending || session.activeTurn)) {
				setCommandNotice(t("agents.chat.commandBusy", { name: command.name }));
				return;
			}
			if (command.kind === "dure") {
				runDureCommand(command.id);
				return;
			}
		}
		// Dure's own commands run on the pane; anything for the provider stays
		// in the draft while the provider has exited.
		if (providerExit) return;
		setCommandNotice(null);
		const target = attachmentTarget;
		if (target.kind === "unavailable" && attachments.length > 0) {
			setAttachmentError({ message: t("agents.chat.attachmentUnavailable") });
			return;
		}
		if (!authority || submissionRef.current?.authority === authority) return;
		const submission = { authority };
		submissionRef.current = submission;
		setSubmittingAuthority(authority);
		// Attachments are saved where the Agent runs first — the delivered text
		// references them by absolute path, the same contract quick dispatch
		// uses. Files saved for a place the Agent no longer runs are never sent.
		let input = resolution.kind === "command" ? text.trim() : text;
		try {
			if (attachments.length > 0 && target.kind !== "unavailable") {
				if (!binding) return;
				let paths: string[];
				if (target.kind === "host")
					setUploadingTo({ authority, host: target.hostName });
				const saveScope = JSON.stringify([
					binding.interactionSessionId,
					target.kind,
					target.kind === "host" ? target.hostId : "",
				]);
				try {
					paths = await savedAttachmentsRef.current!.save(
						saveScope,
						attachments,
						(files) =>
							saveChatSessionAttachments(
								target,
								binding.interactionSessionId,
								files,
							),
					);
				} catch (cause) {
					// The person sees the sentence and the system's words; the
					// log keeps the command's code too.
					console.warn("[chat] attachments not saved", cause);
					if (authorityRef.current === authority) {
						setAttachmentError(presentChatAttachmentFailure(target, cause));
					}
					return;
				}
				const current = attachmentTargetRef.current;
				if (!sameChatAttachmentTarget(current, target)) {
					if (
						authorityRef.current === authority &&
						current.kind === "unavailable"
					) {
						setAttachmentError({
							message: t("agents.chat.attachmentUnavailable"),
						});
					}
					return;
				}
				input = buildPromptWithAttachments(input, paths);
			}
			const activeSession = sessionRef.current;
			if (
				authorityRef.current !== authority ||
				!chatDraft.isCurrent() ||
				blockedRef.current ||
				!mayEditDraft() ||
				!activeSession ||
				activeSession.phase !== "ready" ||
				activeSession.retryTurnAvailable ||
				currentProviderExit(activeSession)
			) {
				return;
			}
			setAttachmentError(null);
			savedAttachmentsRef.current?.clear();
			// The session steers the running turn, starts a new one, or queues the
			// message when a turn starts or ends meanwhile.
			setDraft("");
			clearAttachments();
			try {
				await activeSession.send(input, (returned, cause) => {
					if (authorityRef.current !== authority) return;
					setAttachmentError({
						message: cause instanceof Error ? cause.message : String(cause),
					});
					setDraft((current) => (current ? current : returned));
				});
				if (binding) track("message_sent", { provider: binding.providerId });
			} catch {
				// A send the session retains is offered as Retry or Edit; restoring
				// the draft could invite a second, differently identified send.
			}
		} catch (cause) {
			if (authorityRef.current === authority) {
				setAttachmentError({
					message: cause instanceof Error ? cause.message : String(cause),
				});
			}
		} finally {
			setUploadingTo((current) =>
				current?.authority === authority ? null : current,
			);
			if (submissionRef.current === submission) {
				submissionRef.current = null;
				setSubmittingAuthority((current) =>
					current === authority ? null : current,
				);
			}
		}
	};

	const restoreRetryableTurn = () => {
		if (!mayEditDraft()) return;
		void session
			.editRetryableTurn((restored) => {
				setDraft((current) => (current ? `${restored}\n${current}` : restored));
			})
			.catch(() => {});
	};
	// A send still unconfirmed when the provider is known to have exited goes
	// back to the draft, once per exit, by the same path as "Edit original
	// message": nothing is running that could take it, so it is never left
	// as an unconfirmed retry.
	useEffect(() => {
		if (
			!providerExit ||
			!exitedSendPending ||
			session.sending ||
			disabled ||
			draftMoving ||
			!mayEditDraft()
		)
			return;
		setReturnedExitedSendFor(providerExit.itemId);
		restoreRetryableTurn();
	}, [providerExit, exitedSendPending, session.sending, disabled, draftMoving]);

	const inputRef = useRef<HTMLTextAreaElement>(null);
	const inputDisabled =
		disabled ||
		draftMoving ||
		replacementInFlight ||
		submissionInFlight ||
		session.phase !== "ready" ||
		session.sending;
	usePaneInputFocus({ paneApi, inputRef, inputReady: !inputDisabled });

	const commandQuery = inputDisabled ? null : slashCommandQuery(draft);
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
			onSubmit={() => void submit()}
			notices={
				<>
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
					{attachmentError && (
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
								onClick={() => setCommandNotice(null)}
							>
								<X aria-hidden="true" />
							</IconButton>
						</ChatAlert>
					)}
					{session.actionError && !exitedSendReturning && (
						<ChatAlert className="mb-2 flex-wrap items-center">
							<ActionErrorText presentation={presentActionError(session.actionError)} />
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
									{!providerExit && (
										<Button
											type="button"
											size="xs"
											variant="outline"
											onClick={() => void session.retryTurn().catch(() => {})}
										>
											{t("agents.chat.retrySend")}
										</Button>
									)}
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
				</>
			}
			header={
				<>
					{runtimeRepair ? (
						<ChatRuntimeRepairNotice
							view={runtimeRepair}
							disabled={disabled || replacementInFlight}
						/>
					) : providerExit ? (
						<ChatProviderExitNotice
							exit={providerExit}
							session={session}
							disabled={
								disabled ||
								replacementInFlight ||
								session.phase !== "ready" ||
								session.reconnecting
							}
						/>
					) : (
						loginWait && (
							<ChatAlert tone="warn" surface="strip" role="status">
								<span data-selectable className="block">
									{loginWait.message}
								</span>
							</ChatAlert>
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
											onClick={() => {
												if (!mayEditDraft()) return;
												void session
													.dequeueMessage(input.clientMessageId, (removed) => {
														if (!mayEditDraft()) return false;
														setDraft((current) =>
															current ? `${current}\n${removed}` : removed,
														);
														return true;
													})
													.catch(() => {});
											}}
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
										<span className="min-w-0 flex-1 truncate">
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
					<ChatComposerAttachments
						attachments={attachments}
						// A send keeps its files in the draft until they are saved
						// where the Agent runs; then the message takes them.
						status={
							submissionInFlight && uploadingTo?.authority === authority
								? t("agents.chat.attachmentUploading", {
										host: uploadingTo.host,
									})
								: undefined
						}
						onRemove={submissionInFlight ? undefined : removeAttachment}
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
				onValueChange: (value) => {
					beginInputLatencySample();
					setDraft(value);
					palette.restart();
					if (commandNotice) setCommandNotice(null);
				},
				onKeyDown: palette.onKeyDown,
				...palette.inputAria,
				...attachmentInput,
				disabled: inputDisabled,
			}}
			controls={
				<>
					{launchSelection
						? !replacementInFlight && (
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
										// pane, told of its own composer's send, holds them too.
										(submissionInFlight &&
											(!launchSelection.presentation.nextTurn ||
												!onSubmittingChange))
									}
								/>
							)
						: onOpenLaunchPane && (
								<AgentLaunchInPaneControl onOpen={onOpenLaunchPane} />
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
			action={
				<div className="flex items-center gap-1.5">
					<ChatContextIndicator
						session={session}
						hidden={replacementInFlight}
					/>
					{canInterrupt && session.activeTurn ? (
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
							disabled={
								disabled ||
								draftMoving ||
								switchInFlight ||
								submissionInFlight ||
								(!draft.trim() && attachments.length === 0) ||
								session.sending ||
								session.retryTurnAvailable ||
								session.phase !== "ready" ||
								providerExit !== undefined
							}
						/>
					)}
				</div>
			}
		/>
	);
}
