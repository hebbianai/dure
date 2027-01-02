import { useEffect, useMemo, useRef, useState } from "react";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import {
	type ActionErrorPresentation,
	presentActionError,
} from "@/lib/agents/chat/actionErrorPresentation";
import { agentChatErrorMessage, cloudInputRefusal } from "@/lib/agents/chat/agentChatConnectionError";
import { sameAgentRuntimeFence } from "@/lib/agents/chat/agentConversationContract";
import { EMPTY_CHAT_DRAFT } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { RUNTIME_UNAVAILABLE } from "@/lib/agents/chat/agentChatSubmissionController";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	type ChatAttachmentTarget,
	presentChatAttachmentFailure,
	sameChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { cloudChatIsFinal } from "@/lib/agents/chat/finalCloudChat";
import { observedProviderCommands } from "@/lib/agents/chat/observedRuntimeFacts";
import {
	chatSlashCommands,
	type DureChatCommandId,
	resolveSlashCommand,
} from "@/lib/agents/chat/slashCommands";
import {
	chatDraftHasContent,
	chatDraftIsEmpty,
	draftWithInput,
	editedWorkInput,
	isWorkInputId,
	withoutWorkFile,
	workDraftFiles,
} from "@/lib/agents/chat/workMessageDraft";
import { createPromptAttachmentSave } from "@/lib/agents/promptAttachmentSave";
import { saveChatSessionAttachments } from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { privateRefusal, privateRefusalMessage } from "@/lib/work/privateDetails";
import { track } from "@/lib/ipc/telemetry";

/** How a send ended: the session took the message (`sent`); it kept a send
 * it could not confirm, offered as Retry or Edit (`unconfirmed`); or the
 * message did not go (`failed`): its files could not be saved and it never
 * left the draft, or the session gave it back for the draft. */
type ChatComposerSent = "sent" | "unconfirmed" | "failed";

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

/** The one send of a Chat Agent's composer, through the window's shared
 * session: the draft it takes from the shared chat draft store and the
 * files read into it, whether the field takes text and Send is open
 * (`chatComposerGate`), the slash command a message names, the files it
 * saves first at `attachmentTarget`, where the Agent runs, the checks it
 * makes again right before the session is asked, and what it says of a
 * send that did not go. The composer (`ChatComposer`) runs it and draws
 * what it returns. It draws nothing and touches no element itself, so a
 * part with no composer on screen can run the very same send, as the quick
 * message box does for a terminal Agent (#3098). */
export function useChatComposerSend({
	session,
	disabled,
	attachmentTarget = CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	launchSelection,
	replacing = false,
	onSubmittingChange,
	onOpenModelPicker,
	onNewConversation,
}: {
	session: AgentChatSessionView;
	/** The surface closed the conversation: nothing is written or sent. */
	disabled: boolean;
	attachmentTarget?: ChatAttachmentTarget;
	/** The pills of the Agent's pane, where a surface follows them: a pick
	 * that waits for the backend's answer holds Send. */
	launchSelection?: {
		readonly presentation: Pick<AgentLaunchSelectionPresentationV1, "switching">;
	};
	/** A switch replaces the runtime: only the pane tells one from a pick
	 * its runtime takes in place. */
	replacing?: boolean;
	/** Told while a send of this composer is on its way. */
	onSubmittingChange?: (submitting: boolean) => void;
	/** `/model`: opens the composer's model pill. Given only while that pill
	 * is on screen; without it the command does not exist here. */
	onOpenModelPicker?: () => void;
	/** `/clear`: the pane's "new conversation" control. Without it the
	 * command does not exist here. */
	onNewConversation?: () => void;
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
		updateDraft,
	} = chatDraft;
	const draft = composed.text;
	const { workMessage } = composed;
	const workFiles = useMemo(() => workDraftFiles({ workMessage }), [workMessage]);
	const hasContent = useMemo(() => chatDraftHasContent(composed), [composed]);
	const [attachmentError, setAttachmentError] =
		useState<ActionErrorPresentation | null>(null);
	const rows = session.page?.rows;
	const providerCommands = useMemo(
		() => observedProviderCommands(rows ? { rows } : undefined),
		[rows],
	);
	const [submittingAuthority, setSubmittingAuthority] = useState<string | null>(
		null,
	);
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
	// The conversation shows its provider exited and no Resume relaunched it,
	// or its queued prompt waits on a Resume or its own login (#3475). The
	// composer says so and offers Resume. It sends all the same: the backend
	// starts the Chat for the message, or refuses it and the draft stays.
	const runtime = binding?.runtime;
	const providerExit = useMemo(
		() =>
			currentProviderExit({
				page: rows && runtime && { rows, binding: { runtime } },
				providerResume: session.providerResume,
				runtimeWait: session.runtimeWait,
			}),
		[rows, runtime, session.providerResume, session.runtimeWait],
	);
	const providerExitRef = useRef(providerExit);
	providerExitRef.current = providerExit;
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
	// No start can take a message for a cloud Chat that can't go on. A send it
	// already refused still returns to the draft.
	const final = providerExit !== undefined && cloudChatIsFinal(session.page);
	const closed = disabled || final;
	blockedRef.current = closed || replacementInFlight || draftMoving;
	const { deferSubmit, holdSubmit, attachments, clear: clearAttachments, remove: removeAttachment, inputProps: attachmentInput } = usePromptAttachments({
		attachments: composed.attachments,
		setAttachments,
		scope: closed || replacementInFlight || draftMoving || !authority ? null : `${authority}:${draftEpoch}`,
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
	const modelCommandAvailable = onOpenModelPicker !== undefined;
	const newConversationAvailable = onNewConversation !== undefined;
	const slashCommands = useMemo(
		() =>
			chatSlashCommands(providerCommands, {
				clear: newConversationAvailable,
				model: modelCommandAvailable,
			}),
		[providerCommands, newConversationAvailable, modelCommandAvailable],
	);

	const runDureCommand = (id: DureChatCommandId) => {
		if (!mayEditDraft()) return;
		setDraft("");
		setCommandNotice(null);
		if (id === "model") onOpenModelPicker?.();
		else onNewConversation?.();
	};

	/** Puts input the cloud was not given for its private details back into the
	 * draft, as it was sent, and says so there. It goes to the draft also where
	 * no composer shows it now. False leaves the input with the session. */
	const giveBackPrivate = (input: string, cause: unknown, clientMessageId: string) => {
		const refusal = privateRefusal(cause);
		if (!refusal) return undefined;
		let taken = false;
		updateDraft((current) => {
			const next = draftWithInput(current, input, clientMessageId, (typed, sent) => `${sent}\n${typed}`);
			if (!next) return current;
			taken = true;
			return {
				...next,
				refusal: { ...refusal, ...(chatDraftIsEmpty(current) ? {} : { joined: true }) },
			};
		});
		return taken;
	};

	/** Sends the draft, or `override` in its place as a command chosen from
	 * the palette is. Says how the send ended, or nothing where none
	 * started: a rule refused it, or one of Dure's own commands ran. */
	const submit = async (
		override?: string,
	): Promise<ChatComposerSent | undefined> => {
		if (override === undefined && deferSubmit()) return undefined;
		const text = override ?? draft;
		if (
			disabled ||
			!mayEditDraft() ||
			switchInFlight ||
			submissionInFlight ||
			session.retryTurnAvailable ||
			!(override?.trim() || hasContent)
		) {
			return undefined;
		}
		// A slash command runs only when this session can run it: Dure's own
		// map to pane controls, the provider's travel as its own input, and an
		// unknown one stays in the draft with a reason instead of being sent.
		// In Work a slash is the person's text.
		const resolution = workMessage
			? ({ kind: "text" } as const)
			: resolveSlashCommand(text, slashCommands);
		if (resolution.kind === "unknown") {
			setCommandNotice(
				t("agents.chat.commandUnknown", { name: resolution.name }),
			);
			return undefined;
		}
		if (resolution.kind === "command") {
			// The model picker is locked while a turn runs, and a provider
			// command must not be steered into one as plain text.
			const { command } = resolution;
			const waitsForTurn = command.kind === "provider" || command.id === "model";
			if (waitsForTurn && (session.sending || session.activeTurn)) {
				setCommandNotice(t("agents.chat.commandBusy", { name: command.name }));
				return undefined;
			}
			if (command.kind === "dure") {
				runDureCommand(command.id);
				return undefined;
			}
		}
		setCommandNotice(null);
		const target = attachmentTarget;
		if (target.kind === "unavailable" && attachments.length > 0) {
			setAttachmentError({ message: t("agents.chat.attachmentUnavailable") });
			return undefined;
		}
		if (!authority || submissionRef.current?.authority === authority)
			return undefined;
		const submission = { authority };
		submissionRef.current = submission;
		setSubmittingAuthority(authority);
		// Attachments are saved where the Agent runs first — the delivered text
		// references them by absolute path, the same contract quick dispatch
		// uses. Files saved for a place the Agent no longer runs are never sent.
		let input = resolution.kind === "command" ? text.trim() : text;
		try {
			let paths: string[] = [];
			if (attachments.length > 0 && target.kind !== "unavailable") {
				if (!binding) return undefined;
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
					return "failed";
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
					return undefined;
				}
			}
			if (workMessage) input = editedWorkInput(workMessage, text.trim(), paths);
			else if (paths.length > 0) input = buildPromptWithAttachments(input, paths);
			const activeSession = sessionRef.current;
			if (
				authorityRef.current !== authority ||
				!chatDraft.isCurrent() ||
				blockedRef.current ||
				!mayEditDraft() ||
				!activeSession ||
				activeSession.phase !== "ready" ||
				activeSession.retryTurnAvailable
			) {
				return undefined;
			}
			setAttachmentError(null);
			savedAttachmentsRef.current?.clear();
			// The session steers the running turn, starts a new one, or queues the
			// message when a turn starts or ends meanwhile.
			updateDraft(({ attachments }) => ({ text: "", attachments }));
			clearAttachments();
			// The session rejects a send in two ways and says which only by
			// whether it gave the input back: it did (`failed`), or it keeps the
			// send as one it could not confirm.
			let sent: ChatComposerSent = "unconfirmed";
			try {
				const giveBack = (returned: string, cause: unknown, clientMessageId = "") => {
					const back = giveBackPrivate(returned, cause, clientMessageId);
					if (back) sent = "failed";
					if (back !== undefined) return back;
					const shown = authorityRef.current === authority;
					let taken = false;
					// Before what was typed since, as an unconfirmed send goes back.
					if (shown)
						updateDraft((current) => {
							taken = workMessage
								? chatDraftIsEmpty(current)
								: !current.workMessage;
							if (!taken) return current;
							if (workMessage) return composed;
							const text = current.text
								? `${returned}\n${current.text}`
								: returned;
							return { ...current, text };
						});
					// Input the backend refused stays with the session until a
					// draft has it.
					const refused = dureBackendRefused(cause, RUNTIME_UNAVAILABLE);
					const cloud = cloudInputRefusal(cause, activeSession.page);
					if ((refused || cloud) && !taken) return false;
					sent = "failed";
					// The notice of an exit says it was refused, beside its Resume.
					if (shown && !(refused && providerExitRef.current))
						setAttachmentError(
							presentActionError(cloud ?? agentChatErrorMessage(cause)),
						);
					return taken;
				};
				await (workMessage
					? activeSession.send(input, giveBack, workMessage.clientMessageId)
					: activeSession.send(input, giveBack));
				sent = "sent";
				if (binding) track("message_sent", { provider: binding.providerId });
			} catch {
				// A send the session retains is offered as Retry or Edit; restoring
				// the draft could invite a second, differently identified send.
			}
			return sent;
		} catch (cause) {
			if (authorityRef.current === authority) {
				setAttachmentError({
					message: cause instanceof Error ? cause.message : String(cause),
				});
			}
			return "failed";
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

	/** Takes an input back into the draft. False leaves it where it was: the
	 * draft moved away, or a Work message would mix with what it holds. */
	const takeBack = (
		input: string,
		clientMessageId: string,
		joined: (current: string, input: string) => string,
	): boolean => {
		if (!mayEditDraft()) return false;
		let taken = false;
		updateDraft((current) => {
			const next = draftWithInput(current, input, clientMessageId, joined);
			taken = next !== undefined;
			return next ?? current;
		});
		if (!taken) setCommandNotice(t("agents.chat.takeBackNeedsEmptyInput"));
		return taken;
	};
	const editQueuedMessage = (clientMessageId: string) => {
		if (!mayEditDraft()) return;
		// Asked before the message leaves the queue, so a refusal keeps its place.
		if (!chatDraftIsEmpty(composed) && (workMessage || isWorkInputId(clientMessageId))) {
			setCommandNotice(t("agents.chat.takeBackNeedsEmptyInput"));
			return;
		}
		void session
			.dequeueMessage(clientMessageId, (removed) =>
				takeBack(removed, clientMessageId, (current, input) => `${current}\n${input}`),
			)
			.catch(() => {});
	};
	const returnRetryableTurn = (forExit?: string) => {
		if (!mayEditDraft()) return;
		void session
			.editRetryableTurn(
				(restored, clientMessageId) =>
					takeBack(restored, clientMessageId, (current, input) => `${input}\n${current}`),
				forExit,
			)
			.catch(() => {});
	};
	const restoreRetryableTurn = () => returnRetryableTurn();
	const retryRetryableTurn = () =>
		void session
			.retryTurn((input, cause, clientMessageId = "") =>
				giveBackPrivate(input, cause, clientMessageId) ?? false,
			)
			.catch(() => {});
	// A send still unconfirmed when the provider is known to have exited goes
	// back to the draft, once per exit, by the same path as "Edit original
	// message", unless the conversation did take it, which the session looks
	// up first. Several composers can run over one session (the
	// pane's, Work's, the quick message box's sender, #3098), each opening
	// when it will: the session keeps the once, so the words are not written
	// into the one draft again by the next that opens.
	useEffect(() => {
		if (
			!providerExit ||
			!exitedSendPending ||
			session.sending ||
			session.phase !== "ready" ||
			disabled ||
			draftMoving ||
			!mayEditDraft()
		)
			return;
		setReturnedExitedSendFor(providerExit.itemId);
		returnRetryableTurn(providerExit.itemId);
	}, [providerExit, exitedSendPending, session.sending, session.phase, disabled, draftMoving]);

	return {
		/** The draft's text, and its edits through the fence a move between
		 * windows holds. */
		draft,
		draftEpoch,
		holdSubmit,
		setDraft,
		mayEditDraft,
		draftMoving,
		/** The draft's files, and the field's handlers for files brought to it. */
		attachments,
		removeAttachment,
		attachmentInput,
		/** Whether the draft is a message sent in Work, and the files it came
		 * with. */
		editsWorkMessage: workMessage !== undefined,
		/** Drops the message being edited, words and files. */
		discardWorkMessage: () => updateDraft(() => EMPTY_CHAT_DRAFT),
		workFiles,
		removeWorkFile: (path: string) =>
			updateDraft((current) => withoutWorkFile(current, path)),
		/** Files that could not be read in or saved, or a send the session
		 * gave back. */
		attachmentError,
		/** Why a slash command did not run, or a message was not taken back. */
		commandNotice,
		dismissCommandNotice: () => setCommandNotice(null),
		/** The commands a message can name here. */
		slashCommands,
		/** The provider's exit that no Resume has answered. */
		providerExit,
		/** The backend refused a message for that exit: only a Resume starts
		 * the Chat, and the draft stays until then. */
		exitedSendRefused:
			providerExit !== undefined &&
			session.inputRefusedFor !== undefined &&
			sameAgentRuntimeFence(session.inputRefusedFor, runtime),
		/** A send left unconfirmed by that exit is on its way back to the
		 * draft: the notice of it waits for a return that failed. */
		exitedSendReturning,
		/** A pick the runtime takes in place waits for the backend's answer. */
		switchInFlight,
		/** A send of this composer is on its way. */
		submissionInFlight,
		/** The Host that send's files are uploading to, by name. */
		uploadingHost:
			submissionInFlight && uploadingTo?.authority === authority
				? uploadingTo.host
				: undefined,
		/** Whether the field takes text and whether Send is open. */
		gate: chatComposerGate({
			disabled: closed,
			draftMoving,
			replacing: replacementInFlight,
			switching: switchInFlight,
			submitting: submissionInFlight,
			sessionReady: session.phase === "ready",
			sessionSending: session.sending,
			unconfirmedSend: session.retryTurnAvailable,
			hasContent,
		}),
		/** The Chat takes no more messages: the draft can only be copied. */
		draftReadOnly: final && !disabled,
		submit,
		/** Takes a queued message out of the queue, back into the draft. */
		editQueuedMessage,
		/** Returns the send the session keeps unconfirmed to the draft. */
		restoreRetryableTurn,
		/** Sends it again under its ID. */
		retryRetryableTurn,
		/** Why the cloud was not given the draft, until the draft changes.
		 * `submit` sends it as it stands, which the backend takes the second
		 * time, where that is what was refused (`sendAnyway`). */
		refusal: composed.refusal && {
			message: privateRefusalMessage(composed.refusal),
			sendAnyway: !composed.refusal.joined,
		},
	};
}
