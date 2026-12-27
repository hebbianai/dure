import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { type NativeAgentChatState, useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentPromptSend } from "@/components/agents/useNativeAgentPromptSend";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { QuickMessageChatSender } from "@/components/quickMessage/QuickMessageChatSender";
import { useQuickPromptAgent } from "@/components/quickMessage/useQuickPromptAgent";
import { useQuickPromptPortReturned, useQuickPromptSubmit } from "@/components/quickMessage/useQuickPromptPort";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { type LiveNativeConversationRecordV1, nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { quickPromptRead, quickPromptUnavailable, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import type { QuickFailure } from "@/lib/quickMessage/quickMessageProtocol";
import { workPromptAway, workPromptRecord, workPromptShown } from "@/lib/work/workRowBox";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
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
 * Work's column would, never following what the provider writes. While the
 * agent's Host says nothing of the conversation for a moment, it stands in
 * with Send off and the composer's words for that (AwayPromptSender).
 *
 * A Chat agent has no terminal: its composer is its Chat composer, which
 * its session runs (QuickMessageChatSender), by the same rule that shows it
 * in Work's column (WorkConversation.tsx). */
export function QuickMessagePromptSender() {
	const wanted = useQuickPromptAgent();
	if (!wanted) return null;
	const { row, agent } = wanted;
	const chat = agentSessionWindowTarget(agent);
	if (chat?.kind === "chat") {
		return <QuickMessageChatSender key={row} row={row} agent={agent} profile={chat.profile} />;
	}
	return <PromptSender key={row} row={row} agent={agent} />;
}

function PromptSender({ row, agent }: { row: string; agent: Agent }) {
	const { runtime, observed, state: display } = useNativeAgentResponseState(agent);
	// An unobserved agent's display defaults to "exited", as in Work.
	const state = observed ? display : "unknown";
	const chat = useNativeAgentChatState(nativeAgentChatOwnerKey(agent), nativeAgentChatRest({ runtime, state }));
	const conversation = nativeConversationRecord(agent, runtime, state);
	const record = workPromptRecord(conversation, state);
	if (!record) {
		// Its Host says nothing of the conversation for a moment: the agent
		// stays the one written to, and its composer takes no prompt meanwhile.
		// Otherwise Work shows it no composer now, and the box's list says so
		// at its next read.
		return workPromptAway(conversation, state) ? <AwayPromptSender row={row} sending={chat.sending} /> : null;
	}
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

const NOT_SENT = async () => undefined;
const NOTHING = () => undefined;

/** The agent's composer while its Host says nothing of its conversation: it
 * takes no prompt, in the words the composer has for an agent that is not
 * running, and the draft stays to be written. */
function AwayPromptSender({ row, sending }: { row: string; sending: boolean }) {
	const held = quickPromptUnavailable();
	useEffect(() => {
		useQuickPrompt.getState().hand({ row, held, sending, submit: NOT_SENT, edited: NOTHING });
	}, [row, held, sending]);
	useQuickPromptPortReturned(row);
	return null;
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
	const { page, cursor } = useNativeAgentTranscriptPage({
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
	// box's list, until the conversation is read again. Only this read says
	// so: rows of an earlier refresh that a surface still holds, or a failure
	// an earlier read left behind, are what it was asked to replace.
	const failed = useSyncExternalStore(
		nativeTranscriptReads.subscribe,
		useCallback(() => nativeTranscriptReads.failedRead(ownerKey), [ownerKey]),
	);
	const [leftover] = useState(failed);
	const answered = snapshot?.cursor === cursor || (failed !== undefined && failed !== leftover && failed.cursor === cursor);
	const read = quickPromptRead(agent, record);
	useEffect(() => {
		if (composerShown === false && answered) useQuickPrompt.getState().refuse(row, read);
	}, [composerShown, answered, row, read]);

	// The send runs after the render that shows the draft the host wrote.
	const submit = useQuickPromptSubmit(() => send.submit());
	const latest = useRef(send);
	latest.current = send;
	const edited = useCallback(() => latest.current.setAttachmentError(undefined), []);

	// It says nothing of Send until the conversation is read (`unread`): a
	// Send the box asks for meanwhile waits for it in the host. Then the
	// composer's own state decides, in its own words.
	const held =
		composerShown !== true ? "" : send.composer.kind === "ready" ? undefined : (send.reason?.text ?? "");
	const { attachmentError, error, sending } = send;
	// The box has no terminal: this one goes beside its way into Dure.
	const inDure = error?.inTerminal ? error.message : undefined;
	const failure = useMemo((): QuickFailure | undefined => {
		if (attachmentError !== undefined) return { message: attachmentError };
		if (!error || error.inTerminal) return undefined;
		return {
			message: error.message,
			...(error.detail === undefined ? {} : { detail: error.detail }),
			...(error.cause === undefined ? {} : { cause: error.cause }),
			atMs: error.atMs,
			...(error.over ? { over: true as const } : {}),
		};
	}, [attachmentError, error?.message, error?.detail, error?.cause, error?.atMs, error?.over, error?.inTerminal]);
	const unread = composerShown !== true;
	useEffect(() => {
		useQuickPrompt
			.getState()
			.hand({
				row,
				held,
				...(unread ? { unread: true as const } : {}),
				...(inDure === undefined ? {} : { inDure }),
				failure,
				sending,
				submit,
				edited,
			});
	}, [row, held, unread, inDure, failure, sending, submit, edited]);
	useQuickPromptPortReturned(row);
	return null;
}
