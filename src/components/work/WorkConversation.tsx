import { Expand } from "lucide-react";
import type { ReactNode } from "react";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useChatAttachmentTarget } from "@/components/agents/chat/useChatAttachmentTarget";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { useAgentRuntimeRepair } from "@/components/agents/chat/useAgentRuntimeRepair";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeRepairStep } from "@/lib/agents/agentRuntimeRepair";
import { NativeAgentChatComposer } from "@/components/agents/NativeAgentChatComposer";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import {
	type NativeAgentChatState,
	useNativeAgentChatState,
} from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { PanelStatus } from "@/components/common/PanelStatus";
import { DismissContinuedNote } from "@/components/sessions/ContinuedConversationNote";
import { useContinuedConversationNote } from "@/components/sessions/useContinuedConversationNote";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { Button } from "@/components/ui/button";
import { useWorkEndedRecovery } from "@/components/work/useWorkEndedRecovery";
import { useAgentPaneLaunchSelection } from "@/components/workspace/useAgentSessionWindowLaunchSelection";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import {
	type NativeConversationRecordV1,
	nativeConversationRecord,
} from "@/lib/agents/nativeConversationView";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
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
 * what the composer cannot answer goes to the large window. `readOnly` is
 * the conversation alone, beside the place the person writes to the agent:
 * no composer, goal or request card, only an ended session's way back. */
export function WorkConversation({
	agent,
	paneId,
	launchPaneId = paneId,
	onOpenLargeWindow,
	readOnly = false,
}: {
	agent: Agent;
	/** The agent's pane in a Space of this window; absent when it has none. */
	paneId?: string;
	/** The agent's pane whose launch pills the composer offers: `paneId`, or
	 * a hidden pane, which stays mounted and keeps publishing them. */
	launchPaneId?: string;
	/** Absent when the agent has no large window. */
	onOpenLargeWindow?: () => void;
	readOnly?: boolean;
}) {
	const target = agentSessionWindowTarget(agent);
	return (
		<section
			aria-label={t("work.conversation.label")}
			data-slot="work-conversation"
			className="relative flex min-h-0 flex-1 flex-col"
		>
			<ChatFileLinks agent={agent}>
				{target?.kind === "chat" ? (
					<WorkChatConversation
						agent={agent}
						profile={target.profile}
						launchPaneId={launchPaneId}
						readOnly={readOnly}
					/>
				) : (
					<WorkNativeConversation
						agent={agent}
						paneId={paneId}
						launchPaneId={launchPaneId}
						onOpenLargeWindow={onOpenLargeWindow}
						readOnly={readOnly}
					/>
				)}
			</ChatFileLinks>
		</section>
	);
}

function WorkChatConversation({
	agent,
	profile,
	launchPaneId,
	readOnly,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	launchPaneId?: string;
	readOnly: boolean;
}) {
	// The window's shared lease on the session: the pane, its large window
	// and this column read and send through the same controller.
	const session = useAgentChatSession(agent.id, profile);
	const attachmentTarget = useChatAttachmentTarget(agent);
	const { fontSize, lineHeight } = useChatContentTypography();
	const identity = session.draftIdentity;
	// A runtime change that did not start the Agent stops every surface's
	// input alike, so the column offers its Resume too. Signing in and the
	// account menu belong to the Agent's pane.
	const repair = useAgentRuntimeRepair(agent.id, {
		canSignIn: false,
		canChooseAccount: false,
	});
	const runtimeRepair = repair && {
		...repair.presentation,
		run: (step: AgentRuntimeRepairStep) => {
			if (step === "resume") repair.resume();
		},
	};
	// The model, effort and permissions of the agent's pane, while that pane
	// is in this window: every pick runs there (#2718). Like a shared
	// conversation, the column runs no other pane controls: it has no
	// recovery or new conversation, and its team is the managed list above,
	// so there is no team line.
	const launchSelection = useAgentPaneLaunchSelection(launchPaneId);
	if (readOnly) {
		return (
			<AgentChatTranscript
				session={session}
				typography={{ fontSize, lineHeight }}
				attachmentTarget={attachmentTarget}
			/>
		);
	}
	return (
		<AgentChatTranscript
			session={session}
			typography={{ fontSize, lineHeight }}
			attachmentTarget={attachmentTarget}
			offersModelPicker={launchSelection !== undefined}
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
				runtimeRepair={runtimeRepair}
				launchSelection={launchSelection}
				onOpenLaunchPane={() => revealAgent(agent.id)}
			/>
		</AgentChatTranscript>
	);
}

function WorkNativeConversation({
	agent,
	paneId,
	launchPaneId,
	onOpenLargeWindow,
	readOnly,
}: {
	agent: Agent;
	paneId?: string;
	launchPaneId?: string;
	onOpenLargeWindow?: () => void;
	readOnly: boolean;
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
	// The model, effort and permissions of the pane that owns the agent's
	// runtime, while that pane is in this window: every pick runs there.
	const launchSelection = useAgentPaneLaunchSelection(launchPaneId);
	// A signed-out provider takes no prompt: the composer's place says what
	// holds it, in the words its phone card uses.
	const held =
		!readOnly && state === "signedOut" ? (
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
			launchSelection={launchSelection}
			onOpenLargeWindow={onOpenLargeWindow}
			readOnly={readOnly}
		/>
	) : (
		<>
			<WorkNoConversation onOpenLargeWindow={onOpenLargeWindow} />
			{!readOnly && <WorkContinuedNote agent={agent} />}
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
	launchSelection,
	onOpenLargeWindow,
	readOnly,
}: {
	agent: Agent;
	record: NativeConversationRecordV1;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** In the composer's place while the provider takes no prompt. */
	held?: ReactNode;
	paneId?: string;
	/** The launch pills of the agent's pane, which runs every pick. Without
	 * them the composer offers the way to that pane. */
	launchSelection?: AgentLaunchSelectionSurface;
	onOpenLargeWindow?: () => void;
	readOnly: boolean;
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
		busy: live?.runtime.activity === "working",
		// Only a running session has a sent prompt still to show.
		pending: live ? livePending : undefined,
	});
	const { fontSize, lineHeight } = useChatContentTypography();
	// Under the transcript: a live session takes a prompt, also when its
	// record can't be read. The terminal lives in the large window: what the
	// composer cannot answer continues there. Read only, a live session has
	// nothing under it.
	const prompt = !live ? (
		<WorkEndedSession agent={agent} paneId={paneId} />
	) : readOnly ? null : (
		<>
			<WorkContinuedNote agent={agent} />
			{held ?? (
				<NativeAgentChatComposer
					agent={agent}
					runtime={live.runtime}
					state={state}
					chat={chat}
					paneId={paneId}
					launchSelection={launchSelection}
					onOpenLaunchPane={() => revealAgent(agent.id)}
					onContinueInTerminal={onOpenLargeWindow}
				/>
			)}
		</>
	);
	if (page === undefined && !readFailure) {
		return <PanelStatus role="status">{t("common.loading")}</PanelStatus>;
	}
	if (!page && !live) {
		// A provider may delete an ended session's history: there is then no
		// record to show, which is not a failure to report.
		return readFailure === "missing" ? (
			<WorkNoConversation onOpenLargeWindow={onOpenLargeWindow} />
		) : (
			<PanelStatus role="alert">
				{t("agents.nativeChat.transcriptUnavailable")}
			</PanelStatus>
		);
	}
	if (!page) {
		return (
			<div
				className="@container/chat flex min-h-0 flex-1 flex-col"
				style={{ fontSize, lineHeight }}
			>
				<PanelStatus role="alert" className="h-auto min-h-0 flex-1">
					{t("agents.nativeChat.transcriptUnavailable")}
				</PanelStatus>
				{prompt}
			</div>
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
			{prompt}
		</div>
	);
}

/** One quiet line level with the composer: in its place, why the agent takes
 * no prompt here, or above it. */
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

/** Above the composer and level with it, once, after the column followed its
 * conversation to another account. */
function WorkContinuedNote({ agent }: { agent: Agent }) {
	const text = useContinuedConversationNote(agent);
	if (!text) return null;
	return (
		<WorkQuietLine slot="work-continued-note">
			<span role="status" className="min-w-0">
				{text}
			</span>
			<DismissContinuedNote agentId={agent.id} />
		</WorkQuietLine>
	);
}

/** In the composer's place once the session has ended: the end bar its pane
 * shows, so the two never disagree. */
function WorkEndedSession({ agent, paneId }: { agent: Agent; paneId?: string }) {
	const { recovery, signInRequired } = useWorkEndedRecovery(agent, paneId);
	return (
		<StructuredTerminalRecoveryStatus
			error="session_exited"
			attachRecovery={recovery}
			signInRequired={signInRequired}
		/>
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
