import { CHAT_ATTACHMENTS_UNAVAILABLE } from "@/lib/agents/chat/chatAttachmentTarget";
import { remoteCloudSession } from "../../../cli/lib/contracts/remote-cloud.mjs";
import { claudeCloudSession } from "../../../cli/lib/contracts/claude-cloud.mjs";
import { Button } from "@/components/ui/button";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { type ReactNode, useEffect, useState } from "react";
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
import { TerminalView } from "@/components/terminal/TerminalView";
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
import { workPromptRecord, workPromptShown } from "@/lib/work/workRowBox";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The agent's conversation in a Work column with the composer each agent
 * has elsewhere: a Chat Agent's committed timeline, goal and composer
 * through the window's shared session, and a local terminal's provider
 * transcript (`nativeConversationRecord`): while it runs, with the native
 * composer on the Host's prompt path, and once its session has ended,
 * the last conversation it recorded, read only. A terminal agent without
 * readable history shows its existing session in place. */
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
	/** Read-only session view beside a direct conversation: omits the second
	 * composer while keeping pending requests answerable where they appear. */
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
						launchPaneId={readOnly ? undefined : launchPaneId}
						readOnly={readOnly}
					/>
				) : (
					<WorkNativeConversation
						agent={agent}
						paneId={paneId}
						launchPaneId={readOnly ? undefined : launchPaneId}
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
	const cloud =
		session.page?.place?.kind === "cloud" && cloudProvider(agent.provider);
	const hosted = claudeCloudSession(session.page?.place, session.page);
	const remote = remoteCloudSession(session.page?.place, session.page);
	const resultLink = hosted?.result;
	const lostThread = Boolean(
		cloud &&
			!remote &&
			session.page &&
			!session.page.activeTurn &&
			!session.page.binding.providerConversationRef,
	);
	const localTarget = useChatAttachmentTarget(agent);
	const attachmentTarget = cloud ? CHAT_ATTACHMENTS_UNAVAILABLE : localTarget;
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
	const launchSelection = useAgentPaneLaunchSelection(
		cloud ? undefined : launchPaneId,
	);
	return (
		<AgentChatTranscript
			session={session}
			typography={{ fontSize, lineHeight }}
			attachmentTarget={attachmentTarget}
			offersModelPicker={!readOnly && launchSelection !== undefined}
			renderPending={(pending) => (
				<AgentChatPendingAnswer session={session} pending={pending} />
			)}
		>
			{remote ? (
				<p role="status" className="px-3 py-1 text-meta text-muted-foreground">
					{remote.projectName && <span>{remote.projectName} · </span>}
					{t(`work.cloud.remote.${remote.status}`)}
				</p>
			) : hosted ? (
				<div className="flex flex-wrap items-center gap-x-2 px-3 py-1 text-meta text-muted-foreground">
					<span role="status">
						{hosted.status === "working"
							? t(hosted.delivery === "queued" ? "work.cloud.claudeQueued" : "work.cloud.claudeWorking")
							: t("work.cloud.claudeSent")}
					</span>
					<Button type="button" variant="link" size="xs" className="px-0" onClick={() => void openExternalUrl(hosted.url)}>
						{t("work.cloud.claudeOpen")}
					</Button>
					{resultLink && (
						<Button type="button" variant="link" size="xs" className="px-0" onClick={() => void openExternalUrl(resultLink)}>
							{t("work.cloud.claudeResult")}
						</Button>
					)}
					<span>{t("work.cloud.claudeStop")}</span>
				</div>
			) : cloud && (
				<p className="px-3 py-1 text-meta text-muted-foreground">
					{t("work.cloud.runsOn", { name: cloud.name })}
				</p>
			)}
			{lostThread && cloud && (
				<ChatAlert className="mx-2">
					{t("work.cloud.notResumable", { provider: cloud.reviewIn })}
				</ChatAlert>
			)}
			<AgentGoalBar
				key={`${identity.backendProfileId}:${identity.agentId}:${identity.interactionSessionId}`}
				session={session}
			/>
			{!readOnly && (
				<ChatComposer
					session={session}
					disabled={lostThread}
					attachmentTarget={attachmentTarget}
					runtimeRepair={runtimeRepair}
					launchSelection={launchSelection}
					onOpenLaunchPane={cloud ? undefined : () => revealAgent(agent.id)}
				/>
			)}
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
	const { runtime, observed, state: display } = useNativeAgentResponseState(agent);
	// An unobserved agent's display defaults to "exited". That alone cannot
	// select ended history or suppress the terminal on first open.
	const state = observed ? display : "unknown";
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
			launchSelection={launchSelection}
			onOpenLargeWindow={onOpenLargeWindow}
			readOnly={readOnly}
		/>
	) : (
		<>
			{state === "exited" ? (
				<WorkEndedSession agent={agent} paneId={paneId} />
			) : (
				<WorkTerminal
					agent={agent}
					paneId={paneId}
					inputDisabled={readOnly}
				/>
			)}
			<WorkContinuedNote agent={agent} />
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
	// Keep following the provider while the terminal is showing. A readable
	// first page replaces it without reopening the side view. The quick
	// message box offers the agent's composer by the same two rules.
	const shown = workPromptShown(page, !!readFailure);
	if (!page || shown !== true) {
		const pending = shown === "reading";
		if (live) {
			return (
				<>
					<WorkTerminal
						agent={agent}
						paneId={paneId}
						pending={pending}
						inputDisabled={readOnly}
					/>
					<WorkContinuedNote agent={agent} />
					{held}
				</>
			);
		}
		if (pending) return <PanelStatus role="status">{t("common.loading")}</PanelStatus>;
		return (
			<>
				{readFailure && readFailure !== "missing" && (
					<PanelStatus role="alert">{t("agents.nativeChat.transcriptUnavailable")}</PanelStatus>
				)}
				<WorkEndedSession agent={agent} paneId={paneId} />
			</>
		);
	}
	const composer = workPromptRecord(record, state);
	const prompt = live ? (
		<>
			<WorkContinuedNote agent={agent} />
			{held ??
				(composer && !readOnly && (
					<NativeAgentChatComposer
						agent={agent}
						runtime={composer.runtime}
						state={state}
						chat={chat}
						paneId={paneId}
						launchSelection={launchSelection}
						onOpenLaunchPane={() => revealAgent(agent.id)}
						onContinueInTerminal={onOpenLargeWindow}
					/>
				))}
		</>
	) : (
		<WorkEndedSession agent={agent} paneId={paneId} />
	);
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

/** The pane's renderer, with a separate surface and no pane ownership. Never
 * start another session or infer a binding from a project or session ID. */
function WorkTerminal({
	agent,
	paneId,
	pending = false,
	inputDisabled = false,
}: {
	agent: Agent;
	paneId?: string;
	pending?: boolean;
	inputDisabled?: boolean;
}) {
	const { recovery } = useWorkEndedRecovery(agent, paneId);
	const target = agentSessionWindowTarget(agent);
	// Do not attach and resize a live terminal for a fast first read. A slow
	// read still gives the person the session, even if it never resolves.
	const [waiting, setWaiting] = useState(pending);
	useEffect(() => {
		if (!pending) return;
		const timer = window.setTimeout(() => setWaiting(false), 150);
		return () => window.clearTimeout(timer);
	}, [pending]);
	if (pending && waiting) return <PanelStatus role="status">{t("common.loading")}</PanelStatus>;
	if (target?.kind !== "terminal") {
		return <PanelStatus role="status">{t("agents.chat.error.runtimeUnavailable")}</PanelStatus>;
	}
	const { binding } = target;
	return (
		<div data-slot="work-terminal" className="relative min-h-0 min-w-0 flex-1">
			<TerminalView
				key={binding.sessionId}
				sessionId={binding.sessionId}
				surfaceId={`work-terminal:${agent.id}`}
				providerHint={agent.provider}
				kind={agent.sessionKind}
				binding={binding}
				runtimeWorkingDirectory={agent.worktreePath}
				attachRecovery={recovery}
				inputDisabled={inputDisabled}
			/>
		</div>
	);
}
