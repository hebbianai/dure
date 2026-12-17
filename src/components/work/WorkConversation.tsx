import { Expand } from "lucide-react";
import type { ReactNode } from "react";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useChatAttachmentTarget } from "@/components/agents/chat/useChatAttachmentTarget";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { NativeAgentChatComposer } from "@/components/agents/NativeAgentChatComposer";
import { useAgentActivityAt } from "@/components/agents/useAgentActivityAt";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import {
	type NativeAgentChatState,
	useNativeAgentChatState,
} from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { PanelStatus } from "@/components/common/PanelStatus";
import { useRunningConversationPeers } from "@/components/sessions/useRunningConversationPeers";
import { Button } from "@/components/ui/button";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import {
	type NativeConversationRecordV1,
	nativeConversationRecord,
} from "@/lib/agents/nativeConversationView";
import { t, tAround } from "@/lib/i18n";
import { conversationContinuationName } from "@/lib/sessions/recovery/conversationContinuationName";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The agent's conversation in a Work column with the composer each agent
 * has elsewhere: a Chat Agent's committed timeline, goal and composer
 * through the window's shared session, and a local terminal's provider
 * transcript (`nativeConversationRecord`): while it runs, with the native
 * composer on the Host's prompt path, and once its session has ended,
 * the last conversation it recorded, read only. Otherwise a note that there
 * is none. It never mounts a terminal, so showing it or sending from it
 * never changes a terminal's size, and it never takes focus on its own:
 * what the composer cannot answer goes to the large window. */
export function WorkConversation({
	agent,
	paneId,
	onOpenLargeWindow,
}: {
	agent: Agent;
	/** The agent's pane in a Space of this window; absent when it has none. */
	paneId?: string;
	/** Absent when the agent has no large window. */
	onOpenLargeWindow?: () => void;
}) {
	const target = agentSessionWindowTarget(agent);
	return (
		<section
			aria-label={t("work.conversation.label")}
			data-slot="work-conversation"
			className="relative flex min-h-0 flex-1 flex-col"
		>
			{target?.kind === "chat" ? (
				<WorkChatConversation agent={agent} profile={target.profile} />
			) : (
				<WorkNativeConversation
					agent={agent}
					paneId={paneId}
					onOpenLargeWindow={onOpenLargeWindow}
				/>
			)}
		</section>
	);
}

function WorkChatConversation({
	agent,
	profile,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
}) {
	// The window's shared lease on the session: the pane, its large window
	// and this column read and send through the same controller.
	const session = useAgentChatSession(agent.id, profile);
	const attachmentTarget = useChatAttachmentTarget(agent);
	const { fontSize, lineHeight } = useChatContentTypography();
	const identity = session.draftIdentity;
	// Like a shared conversation, the column runs no pane controls: it has no
	// launch selection, recovery or new conversation, and its team is the
	// managed list above, so there is no team line.
	return (
		<AgentChatTranscript
			session={session}
			typography={{ fontSize, lineHeight }}
			attachmentTarget={attachmentTarget}
			renderPending={(pending) => (
				<AgentChatPendingAnswer session={session} pending={pending} />
			)}
		>
			<AgentGoalBar
				key={`${identity.backendProfileId}:${identity.agentId}:${identity.interactionSessionId}`}
				session={session}
			/>
			<ChatComposer
				session={session}
				disabled={false}
				attachmentTarget={attachmentTarget}
			/>
		</AgentChatTranscript>
	);
}

function WorkNativeConversation({
	agent,
	paneId,
	onOpenLargeWindow,
}: {
	agent: Agent;
	paneId?: string;
	onOpenLargeWindow?: () => void;
}) {
	// The Host's runtime and display state, as the pane's own Conversation
	// view reads them.
	const { runtime, state } = useNativeAgentResponseState(agent);
	// The column keeps the conversation's runtime-owned state for as long as
	// it shows the agent, under the pane's owner key, so a momentary drop of
	// the runtime projection does not forget a sent prompt.
	const chat = useNativeAgentChatState(
		nativeAgentChatOwnerKey(agent),
		nativeAgentChatRest({ runtime, state }),
	);
	const record = nativeConversationRecord(agent, runtime, state);
	// A signed-out provider takes no prompt: the composer's place says what
	// holds it, in the words its phone card uses.
	const held =
		state === "signedOut" ? (
			<WorkQuietLine slot="work-signed-out">
				{t("agents.status.signedOutGuidance")}
			</WorkQuietLine>
		) : undefined;
	return record ? (
		<WorkNativeTranscript
			key={`${record.source.conversationId}:${record.terminalEpoch}`}
			agent={agent}
			record={record}
			state={state}
			chat={chat}
			held={held}
			paneId={paneId}
			onOpenLargeWindow={onOpenLargeWindow}
		/>
	) : (
		<>
			<WorkNoConversation onOpenLargeWindow={onOpenLargeWindow} />
			{held}
		</>
	);
}

function WorkNativeTranscript({
	agent,
	record,
	state,
	chat,
	held,
	paneId,
	onOpenLargeWindow,
}: {
	agent: Agent;
	record: NativeConversationRecordV1;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** In the composer's place while the provider takes no prompt. */
	held?: ReactNode;
	paneId?: string;
	onOpenLargeWindow?: () => void;
}) {
	const { ownerKey, snapshot, readFailure, livePending } = chat;
	const live = record.kind === "live" ? record : undefined;
	// An ended conversation has no count and never works: it is read once.
	const { page, older } = useNativeAgentTranscriptPage({
		source: record.source,
		ownerKey,
		snapshot,
		terminalEpoch: record.terminalEpoch,
		turnCompletedCount: live?.runtime.turnCompletedCount,
		working: live?.working ?? false,
		// Only a running session has a sent prompt still to show.
		pending: live ? livePending : undefined,
	});
	const { fontSize, lineHeight } = useChatContentTypography();
	if (page === undefined && !readFailure) {
		return <PanelStatus role="status">{t("common.loading")}</PanelStatus>;
	}
	if (!page) {
		// A provider may delete an ended session's history: there is then no
		// record to show, which is not a failure to report.
		return !live && readFailure === "missing" ? (
			<WorkNoConversation onOpenLargeWindow={onOpenLargeWindow} />
		) : (
			<PanelStatus role="alert">
				{t("agents.nativeChat.transcriptUnavailable")}
			</PanelStatus>
		);
	}
	return (
		<div
			className="@container/chat flex min-h-0 flex-1 flex-col"
			style={{ fontSize, lineHeight }}
		>
			<TranscriptContents
				page={page}
				active={page.activeTurn !== null}
				shimmerTurn={page.activeTurn ?? undefined}
				loadingOlder={older.loading}
				olderHistoryError={
					older.failed ? t("agents.chat.historyBoundary") : undefined
				}
				onLoadOlder={older.loadOlder}
			/>
			{readFailure && (
				<ChatAlert className="m-2 items-center">
					<span className="min-w-0 flex-1">
						{t("agents.nativeChat.transcriptUnavailable")}
					</span>
				</ChatAlert>
			)}
			{/* The terminal lives in the large window: what the composer cannot
			    answer continues there. */}
			{live && held ? (
				held
			) : live ? (
				<NativeAgentChatComposer
					agent={agent}
					runtime={live.runtime}
					state={state}
					chat={chat}
					paneId={paneId}
					onContinueInTerminal={onOpenLargeWindow}
				/>
			) : (
				<WorkEndedSession agent={agent} />
			)}
		</div>
	);
}

/** In place of the composer: one quiet line that says why the agent takes
 * no prompt here. */
function WorkQuietLine({
	slot,
	children,
}: {
	slot: string;
	children: ReactNode;
}) {
	return (
		<div className="px-2 pt-0.5 pb-2 @2xl/chat:px-3 @2xl/chat:pb-3">
			<p
				data-slot={slot}
				className="mx-auto flex min-h-7 max-w-3xl items-center gap-1.5 px-1 text-[0.85em] text-muted-foreground"
			>
				{children}
			</p>
		</div>
	);
}

/** The session ended, and when the agent was last active. The way back is
 * the detail's own large window action, where its pane offers to recover the
 * conversation. While another running Agent holds the conversation, as one
 * that `dure runs resume --conversation` started does, the line says so
 * instead, as the agent's pane does (#1371), and the name selects that Agent
 * here. */
function WorkEndedSession({ agent }: { agent: Agent }) {
	const activityAt = useAgentActivityAt(agent);
	const continuing = useRunningConversationPeers(agent.id)[0];
	const select = useWorkViewStore((state) => state.select);
	if (continuing) {
		const name = conversationContinuationName(agent, continuing);
		const [before, after] = tAround("terminal.recovery.continuesBody", "name");
		// The name in the sentence is the action: said once and whole. It is
		// inline text, not a button box, so a long name breaks between words
		// like the rest of the sentence and keeps its period.
		return (
			<WorkQuietLine slot="work-continued-session">
				<span className="min-w-0 [overflow-wrap:anywhere]">
					{before}
					<span
						role="button"
						tabIndex={0}
						aria-label={t("terminal.recovery.showAgent", { name })}
						className="cursor-pointer rounded-sm text-foreground underline-offset-2 outline-none box-decoration-clone hover:underline focus-visible:underline focus-visible:ring-2 focus-visible:ring-ring/50"
						onClick={() => select(continuing.id)}
						onKeyDown={(event) => {
							if (event.key !== "Enter" && event.key !== " ") return;
							event.preventDefault();
							select(continuing.id);
						}}
					>
						{name}
					</span>
					{after}
				</span>
			</WorkQuietLine>
		);
	}
	return (
		<WorkQuietLine slot="work-ended-session">
			<span>{t("work.conversation.ended")}</span>
			{activityAt !== undefined && (
				<>
					<span aria-hidden="true">·</span>
					<time dateTime={new Date(activityAt).toISOString()}>
						{formatRelativeAge(activityAt)}
					</time>
				</>
			)}
		</WorkQuietLine>
	);
}

/** An agent whose provider keeps no conversation record Dure can read, or
 * one whose record is not readable now. Its live view is still a click
 * away. It needs only its own lines, so the Work detail gives the agents
 * above it the rest (WorkDetail's `work-no-conversation` room). */
function WorkNoConversation({
	onOpenLargeWindow,
}: {
	onOpenLargeWindow?: () => void;
}) {
	return (
		<div
			data-slot="work-no-conversation"
			className="m-auto flex max-w-72 flex-col items-center gap-2 p-4 text-center"
		>
			<p className="text-xs text-muted-foreground">{t("work.conversation.none")}</p>
			{onOpenLargeWindow && (
				<Button type="button" variant="ghost" size="xs" onClick={onOpenLargeWindow}>
					<Expand />
					{t("terminal.largeView.open")}
				</Button>
			)}
		</div>
	);
}
