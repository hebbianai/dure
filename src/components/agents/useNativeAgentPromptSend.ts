import { useEffect, useRef, useState } from "react";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentInputWhileWorking } from "@/components/agents/useNativeAgentInputWhileWorking";
import { useStartCurrentBackend } from "@/components/agents/useStartCurrentBackend";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { useBackendFailureContext } from "@/lib/agents/chat/backendFailure";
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
	type NativeAgentPromptSent,
	nativeAgentDraftAfterSend,
	nativeAgentPromptText,
} from "@/lib/agents/chat/nativeAgentDraft";
import {
	nativeAgentInputFailure,
	nativeAgentInputFailureOver,
	nativeAgentInputMayHaveBeenWritten,
	nativeAgentUnreportedSinceStart,
	presentNativeAgentInputFailure,
} from "@/lib/agents/chat/nativeAgentInputFailure";
import { createPromptAttachmentSave } from "@/lib/agents/promptAttachmentSave";
import { describeExternalFileDropError } from "@/lib/files/externalFileDrop";
import { saveTerminalSessionAttachments } from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import { isFullWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** The one send of a native terminal Agent's composer, on the Host's prompt
 * path: whether a prompt goes now and why not (`nativeAgentChatComposerState`),
 * the draft it takes from the shared chat draft store, the files it saves
 * first where the session's program reads them, and what it notes of the
 * prompt once it went. Every place that sends to the agent as its composer
 * does runs this: the composer (`NativeAgentChatComposer`) and, for the quick
 * message box (#3098), the main window, with no composer drawn. The caller
 * owns the runtime-owned state (`chat`), which the window's surfaces of one
 * conversation share. */
export function useNativeAgentPromptSend({
	agent,
	runtime,
	state,
	chat,
	requestAnswersHere,
	startsBackend,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** The surface shows the card of the approval or question the agent waits
	 * on, which takes its answer. */
	requestAnswersHere: boolean;
	/** The surface offers to start this computer's current backend where a
	 * send failed on an older one; without it the failure names the command
	 * that does. Left out, a full window's composer offers it. */
	startsBackend?: boolean;
}) {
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
	} = chat;
	const chatDraft = useAgentChatDraft(nativeAgentChatDraftIdentity(agent));
	const inputWhileWorking = useNativeAgentInputWhileWorking(agent);
	const draft = chatDraft.draft.text;
	const sessionBinding = isHmuxPaneBinding(agent.runtimeBinding)
		? agent.runtimeBinding
		: undefined;
	// The files a failed send saved, kept for its retry (#1209): this
	// terminal generation's alone, and gone with the surface.
	const savedAttachmentsRef = useRef<ReturnType<typeof createPromptAttachmentSave> | null>(null);
	if (!savedAttachmentsRef.current) {
		savedAttachmentsRef.current = createPromptAttachmentSave();
	}
	const attachmentScope = sessionBinding
		? JSON.stringify([
				agent.id,
				sessionBinding.source,
				sessionBinding.hostId ?? "",
				sessionBinding.workspaceId,
				sessionBinding.sessionId,
				terminalEpoch,
			])
		: "";
	useEffect(() => {
		savedAttachmentsRef.current?.clear();
		return () => savedAttachmentsRef.current?.clear();
	}, [attachmentScope]);
	const [attachmentError, setAttachmentError] = useState<string>();

	// A send that came back unconfirmed kept its draft; once the prompt is
	// seen the draft goes, so Send cannot queue it a second time.
	const seenUnconfirmed = nativeAgentChatSeenUnconfirmed(pending);
	useEffect(() => {
		if (seenUnconfirmed === undefined) return;
		savedAttachmentsRef.current?.clear();
		chatDraft.updateDraft((current) =>
			nativeAgentDraftAfterSend(current, seenUnconfirmed.draft),
		);
		setPending(
			pending.map((prompt) =>
				prompt === seenUnconfirmed ? { ...prompt, unconfirmed: false } : prompt,
			),
		);
	}, [seenUnconfirmed]);

	const limitReached = useAgentAttention((s) => s.recoveryLimits[agent.id]);
	const composer = nativeAgentChatComposerState({
		runtime,
		state,
		sending,
		pending: livePending,
		inputWhileWorking,
		requestAnswersHere,
		limitReached,
	});
	const reason = nativeAgentChatComposerReason(composer);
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
			? presentNativeAgentInputFailure(
					sendError,
					backend,
					startsBackend ?? isFullWindow(),
					nativeAgentUnreportedSinceStart(runtime),
				)
			: undefined;
	const current = useStartCurrentBackend(error?.startCurrent);
	const empty = !draft.trim() && !chatDraft.draft.attachments.length;
	const canSend = composer.kind === "ready" && !chatDraft.moving;

	// The prompt a send writes for the draft it takes: its files saved first
	// where the session's program reads them and the conversation can show
	// them, routed as a paste into its terminal is. A retry of the same
	// unchanged draft for the same terminal generation reuses the saved paths
	// instead of writing another attachment folder (#1209).
	const promptFor = async (sent: AgentChatDraft) => {
		if (sent.attachments.length === 0) return sent.text;
		if (!sessionBinding) throw new Error("session_file_session_unavailable");
		const paths = await savedAttachmentsRef.current!.save(
			attachmentScope,
			sent.attachments,
			(files) =>
				saveTerminalSessionAttachments(sessionBinding, terminalEpoch, files),
		);
		return nativeAgentPromptText(sent.text, paths);
	};

	// Drafting is always open; only submission waits for a prompt that takes
	// it. The draft is read-only for the short in-flight send so the text that
	// clears on success is exactly the text that was written. Says how the
	// send ended, or nothing where none started: the composer takes no prompt
	// now, or the draft is empty.
	const submit = async (): Promise<NativeAgentPromptSent | undefined> => {
		const taken = chatDraft.draft;
		if (
			composer.kind !== "ready" ||
			chatDraft.moving ||
			!chatDraft.mayEdit() ||
			(!taken.text.trim() && taken.attachments.length === 0)
		) {
			return undefined;
		}
		setSendError(undefined);
		current.reset();
		setAttachmentError(undefined);
		setSending(true);
		let text: string;
		try {
			text = await promptFor(taken);
		} catch (cause) {
			setAttachmentError(describeExternalFileDropError(cause, t));
			setSending(undefined);
			return "failed";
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
			savedAttachmentsRef.current?.clear();
			chatDraft.updateDraft((current) =>
				nativeAgentDraftAfterSend(current, taken),
			);
			return "sent";
		} catch (cause) {
			const failure = nativeAgentInputFailure(cause);
			setSendError(failure);
			if (!nativeAgentInputMayHaveBeenWritten(failure)) return "failed";
			setPending(
				nativeAgentChatPendingAfterSend(livePending, snapshot, {
					...sent,
					unconfirmed: true,
				}),
			);
			return "unconfirmed";
		} finally {
			setSending(undefined);
		}
	};

	return {
		chatDraft,
		/** The session a send saves the draft's files for; none takes no files. */
		sessionBinding,
		terminalEpoch,
		sending,
		/** Whether Send is open, and how a message sent now goes in. */
		composer,
		/** What a closed composer says. */
		reason,
		/** What a failed send says, until it is over. */
		error,
		/** The way to a current backend that `error` offers. */
		current,
		/** Files that could not be read in or saved. */
		attachmentError,
		setAttachmentError,
		/** Send readiness and draft content are checked separately while dictating. */
		canSend,
		empty,
		submit,
	};
}
