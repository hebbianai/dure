import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { type NativeAgentChatState, useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentPromptSend } from "@/components/agents/useNativeAgentPromptSend";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { useQuickPromptAgent } from "@/components/quickMessage/useQuickPromptAgent";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import type { NativeAgentPromptSent } from "@/lib/agents/chat/nativeAgentDraft";
import { type LiveNativeConversationRecordV1, nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { quickPromptRead, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import type { QuickFailure } from "@/lib/quickMessage/quickMessageProtocol";
import { workPromptRecord, workPromptShown } from "@/lib/work/workRowBox";
import type { Agent } from "@/types";

/** The composer of the agent the quick message box writes to (#3098), run
 * with nothing drawn, in the window that keeps the box's host. It stands
 * only while the box is open with an agent chosen whose box in Work is the
 * agent's own composer (`useQuickPrompt`'s `wanted`), and goes when the box
 * closes or another is chosen. It runs what Work's column for that agent
 * runs (WorkNativeConversation): the Host's state, the conversation's
 * runtime-owned state under the same owner key, so a prompt sent from the
 * pane, from Work or from the box is sent for all three, and the composer's
 * own send over the same draft. It shows nobody the conversation: it marks
 * nothing read, says no view of it, and reads the transcript only when
 * Work's column would, never following what the provider writes. */
export function QuickMessagePromptSender() {
	const wanted = useQuickPromptAgent();
	if (!wanted) return null;
	return <PromptSender key={wanted.row} row={wanted.row} agent={wanted.agent} />;
}

function PromptSender({ row, agent }: { row: string; agent: Agent }) {
	const { runtime, observed, state: display } = useNativeAgentResponseState(agent);
	// An unobserved agent's display defaults to "exited", as in Work.
	const state = observed ? display : "unknown";
	const chat = useNativeAgentChatState(nativeAgentChatOwnerKey(agent), nativeAgentChatRest({ runtime, state }));
	const record = workPromptRecord(nativeConversationRecord(agent, runtime, state), state);
	// Work shows it no composer now: the box's list says so at its next read.
	if (!record) return null;
	return (
		<LivePromptSender
			key={`${record.source.conversationId}:${record.terminalEpoch}`}
			row={row}
			agent={agent}
			record={record}
			state={state}
			chat={chat}
		/>
	);
}

function LivePromptSender({
	row,
	agent,
	record,
	state,
	chat,
}: {
	row: string;
	agent: Agent;
	record: LiveNativeConversationRecordV1;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
}) {
	const { ownerKey, snapshot, readFailure, livePending } = chat;
	const { page } = useNativeAgentTranscriptPage({
		source: record.source,
		ownerKey,
		snapshot,
		terminalEpoch: record.terminalEpoch,
		turnCompletedCount: record.runtime.turnCompletedCount,
		working: record.working,
		busy: record.runtime.activity === "working",
		// Nothing is drawn, so nothing follows what the provider writes: the
		// conversation is read when Work's column reads it, at each refresh.
		shown: false,
		pending: livePending,
	});
	const composerShown = workPromptShown(page, readFailure !== undefined);
	const send = useNativeAgentPromptSend({
		agent,
		runtime: record.runtime,
		state,
		chat,
		// The box shows no card of what the agent waits on, and no button
		// that starts a backend.
		requestAnswersHere: false,
		startsBackend: false,
	});

	// Work shows the terminal alone for what this read came to: so does the
	// box's list, until the conversation is read again.
	const read = quickPromptRead(agent, record);
	useEffect(() => {
		if (composerShown === false) useQuickPrompt.getState().refuse(row, read);
	}, [composerShown, row, read]);

	// The host writes the box's words into the draft and asks for Send at
	// once: the send runs after the render that shows that draft, as the
	// composer's Send runs on the draft it shows.
	const latest = useRef(send);
	latest.current = send;
	const [asked, setAsked] = useState(0);
	const [asking] = useState<((sent: NativeAgentPromptSent | undefined) => void)[]>(() => []);
	useEffect(() => {
		if (asked === 0) return;
		const answer = asking.splice(0);
		void latest.current.submit().then(
			(sent) => {
				for (const each of answer) each(sent);
			},
			() => {
				for (const each of answer) each(undefined);
			},
		);
	}, [asked, asking]);
	const submit = useCallback(
		() =>
			new Promise<NativeAgentPromptSent | undefined>((resolve) => {
				asking.push(resolve);
				setAsked((count) => count + 1);
			}),
		[asking],
	);
	const edited = useCallback(() => latest.current.setAttachmentError(undefined), []);

	// Send is off, without words, until the conversation is read; then the
	// composer's own state decides, in its own words.
	const held =
		composerShown !== true ? "" : send.composer.kind === "ready" ? undefined : (send.reason?.text ?? "");
	const { attachmentError, error, sending } = send;
	const failure = useMemo((): QuickFailure | undefined => {
		if (attachmentError !== undefined) return { message: attachmentError };
		if (!error) return undefined;
		return {
			message: error.message,
			...(error.detail === undefined ? {} : { detail: error.detail }),
			...(error.cause === undefined ? {} : { cause: error.cause }),
			atMs: error.atMs,
			...(error.over ? { over: true as const } : {}),
		};
	}, [attachmentError, error?.message, error?.detail, error?.cause, error?.atMs, error?.over]);
	useEffect(() => {
		useQuickPrompt.getState().hand({ row, held, failure, sending, submit, edited });
	}, [row, held, failure, sending, submit, edited]);
	useEffect(
		() => () => {
			const prompt = useQuickPrompt.getState();
			if (prompt.port?.row === row) prompt.hand(undefined);
			// A Send it was asked for and never ran took nothing.
			for (const each of asking.splice(0)) each(undefined);
		},
		[row, asking],
	);
	return null;
}
