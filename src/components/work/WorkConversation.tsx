import { claudeCloudSession } from "../../../cli/lib/contracts/claude-cloud.mjs";
import { Button } from "@/components/ui/button";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { type ReactNode, type RefObject, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { GeminiExtensionNotice } from "@/components/agents/GeminiExtension";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { ChatComposerPlace, KeptClear } from "@/components/agents/chat/ChatComposerShell";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { useApprovedPlanPermissionSelection } from "@/components/agents/chat/useApprovedPlanPermissionSelection";
import { useAgentRuntimeRepair } from "@/components/agents/chat/useAgentRuntimeRepair";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { type AgentLaunchSelectionSurface, presentedModel } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeRepairStep } from "@/lib/agents/agentRuntimeRepair";
import { NativeAgentChatComposer } from "@/components/agents/NativeAgentChatComposer";
import { usePaneRehost } from "@/components/workspace/useAgentSessionWindowRehost";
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
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import { useWorkGoOnWithModel } from "@/components/work/useWorkGoOnWithModel";
import { useChatRepairs } from "@/components/agents/chat/useChatRepairs";
import { OpenWorkAccount, useWorkFailureLimit, useWorkTurnRecovery } from "@/components/work/useWorkTurnRecovery";
import { useWorkEndedRecovery } from "@/components/work/useWorkEndedRecovery";
import { useWorkAgentFileContext } from "@/components/work/useWorkFileMentions";
import { WorkFirstDraftOnWake, WorkWriteFirst } from "@/components/work/WorkWriteFirst";
import { WorkUnfinishedBar } from "@/components/work/WorkUnfinishedBar";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import { displayStateAllowsUnfinished } from "@/lib/work/unfinishedNotice";
import { useTerminalLaunchSelectionOwner } from "@/components/agents/useTerminalLaunchSelectionOwner";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import {
	type NativeConversationRecordV1,
	nativeConversationRecord,
} from "@/lib/agents/nativeConversationView";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { openConversationAgent } from "@/lib/sessions/managed/unlistedConversationHolder";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { supportsAccounts } from "@/lib/agents/providers";
import { providerShutdownMessage } from "@/lib/agents/startStepFailure";
import { t } from "@/lib/i18n";
import { TERMINAL_INPUT_ATTRIBUTE } from "@/lib/terminal/interaction/terminalInputMarker";
import { CHAT_QUIET_LABEL } from "@/lib/ui/chatQuietAction";
import { momentLabel } from "@/lib/ui/moment";
import { workPromptRecord, workPromptShown } from "@/lib/work/workRowBox";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

type FirstMessage = { profile: string; name: string; reviewAction?: ReactNode };

/** The agent's conversation in a Work column with the composer each agent
 * has elsewhere: a Chat Agent's committed timeline, goal and composer
 * through the window's shared session, and a local terminal's provider
 * transcript (`nativeConversationRecord`): while it runs, with the native
 * composer on the Host's prompt path, and once its session has ended,
 * the last conversation it recorded, read only. A terminal agent without
 * readable history shows its existing session in place. */
export function WorkConversation({
	agent,
	firstMessage,
	paneId,
	onOpenLargeWindow,
	composerPlaceholder,
	composerLabel,
	composerHint,
	forceTerminal = false,
	onShowTerminal,
	hideRequestCards = false,
	focusTerminalToken,
	onTranscriptReadable,
}: {
	agent: Agent;
	/** Only the main column can open the person's first conversation. */
	firstMessage?: FirstMessage;
	/** The agent's pane in a Space of this window; absent when it has none. */
	paneId?: string;
	/** Absent when the agent has no large window. */
	onOpenLargeWindow?: () => void;
	/** Optional placeholder override when the session composer sits beside a
	 * Work conversation box. */
	composerPlaceholder?: string;
	/** Optional accessible name override when the session composer sits beside
	 * a Work conversation box, so screen readers distinguish the two boxes. */
	composerLabel?: string;
	/** Optional quiet helper line above the session composer explaining that
	 * input goes straight to the live agent session rather than the thread. */
	composerHint?: string;
	/** When true for a live native terminal agent, show the terminal in place
	 * instead of its observer Conversation transcript. */
	forceTerminal?: boolean;
	/** Switches this native agent to its terminal view in place when asked from
	 * inside the conversation (for instance, a terminal-only request card). */
	onShowTerminal?: () => void;
	/** Suppresses inline approval/question cards when the host side panel pins
	 * that same answerable card at the top of the panel. */
	hideRequestCards?: boolean;
	/** Incremented when an explicit action opens the terminal view in place to
	 * answer a dialog, moving keyboard focus onto the terminal input. */
	focusTerminalToken?: number;
	/** Says whether a live terminal agent has a transcript to read here, also
	 * while its terminal shows instead: the terminal then stays in place as the
	 * transcript arrives. Undefined while that is still read. Keep it stable. */
	onTranscriptReadable?: (readable: boolean | undefined) => void;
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
						reviewAction={firstMessage?.reviewAction}
						composerPlaceholder={composerPlaceholder}
						composerLabel={composerLabel}
						composerHint={composerHint}
						hideRequestCards={hideRequestCards}
					/>
				) : (
					<WorkNativeConversation
						agent={agent}
						firstMessage={firstMessage}
						paneId={paneId}
						onOpenLargeWindow={onOpenLargeWindow}
						composerPlaceholder={composerPlaceholder}
						composerLabel={composerLabel}
						composerHint={composerHint}
						forceTerminal={forceTerminal}
						onShowTerminal={onShowTerminal}
						hideRequestCards={hideRequestCards}
						focusTerminalToken={focusTerminalToken}
						onTranscriptReadable={onTranscriptReadable}
					/>
				)}
			</ChatFileLinks>
		</section>
	);
}

function WorkChatConversation({
	agent,
	profile,
	reviewAction,
	composerPlaceholder,
	composerLabel,
	composerHint,
	hideRequestCards,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	reviewAction?: ReactNode;
	composerPlaceholder?: string;
	composerLabel?: string;
	composerHint?: string;
	hideRequestCards: boolean;
}) {
	// The window's shared lease on the session: the pane, its large window
	// and this column read and send through the same controller.
	const session = useAgentChatSession(agent.id, profile);
	// What the column's composer takes: its cloud, where its files go and
	// the agent's launch pills. Like a shared conversation, the column runs
	// no other pane controls: it has no new conversation, and its
	// team is the managed list above, so there is no team line.
	const {
		cloud,
		remote,
		disabled: lostThread,
		attachmentTarget,
		launch,
		launchSelection,
		composer,
	} = useWorkChatComposerInputs(agent, session);
	// An approved plan is followed here too: the agent may have no pane.
	useApprovedPlanPermissionSelection(session, launch);
	const resting = useAgentAttention((state) => state.restingSince[agent.id] !== undefined);
	const shutdown = resting && providerShutdownMessage(agent.provider);
	const hosted = claudeCloudSession(session.page?.place, session.page);
	const resultLink = hosted?.result;
	const { fontSize, lineHeight } = useChatContentTypography();
	const identity = session.draftIdentity;
	// A runtime change that did not start the Agent stops every surface's
	// input alike, so the column offers its Resume and sign-in too. The
	// account menu belongs to the Agent's pane.
	const signIn = useWorkAgentSignIn(agent);
	const needed = useWorkNeedsSignIn(agent);
	const restingAfterFailure = useAgentAttention((state) =>
		Boolean(state.restingAfterFailure[agent.id]),
	);
	const chatUnfinishedProfile =
		agentManagerBackendProfileId(agent) ?? profile.backendProfileId;
	const latestFailure = session.page?.latestFailure;
	const rows = session.page?.rows;
	const failure = useMemo(() => latestTurnFailure(latestFailure, rows), [latestFailure, rows]);
	const limit = useWorkFailureLimit(agent, failure, presentedModel(launchSelection?.presentation));
	const goOnWithModel = useWorkGoOnWithModel(agent, launchSelection && limit, useGoOn(agent, failure?.itemId));
	const recovery = {
		...useWorkTurnRecovery(agent, failure?.createdAtMs),
		...useChatRepairs(agent.id, session.page),
		...(limit && { limit }),
		goOnWithModel,
	};
	const repair = useAgentRuntimeRepair(agent.id, {
		backendProfileId: profile.backendProfileId,
		canSignIn: signIn !== undefined,
		canChooseAccount: false,
	});
	const runtimeRepair = repair && {
		...repair.presentation,
		signInLabel: signIn?.label,
		openHolder: (agentId: string) => void openConversationAgent(agentId, profile.backendProfileId,
			(id) => useWorkConversationStore.getState().select(agentKey(profile.backendProfileId, id))),
		removeSource: () => openAgentRemovalDialog(agent),
		run: (step: AgentRuntimeRepairStep) => {
			if (step === "resume") repair.resume();
			else if (step === "sign_in") {
				void signIn?.open().then((opened) => {
					if (opened) repair.noteSignIn();
				});
			}
		},
	};
	return (
		<AgentChatTranscript
			session={session}
			typography={{ fontSize, lineHeight }}
			attachmentTarget={attachmentTarget}
			recovery={recovery}
			runtimeRepair={runtimeRepair}
			offersModelPicker={launchSelection !== undefined}
			composerClosed={
				!!shutdown || lostThread || launchSelection?.presentation.switching === true
			}
			renderPending={
				hideRequestCards
					? () => null
					: (pending) => (
							<AgentChatPendingAnswer session={session} pending={pending} />
						)
			}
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
				menuId={`work:${agent.id}`}
				key={`${identity.backendProfileId}:${identity.agentId}:${identity.interactionSessionId}`}
				session={session}
			/>
			{!failure &&
				!runtimeRepair &&
				!lostThread &&
				!needed.signIn &&
				!restingAfterFailure &&
				!session.page?.activeTurn &&
				(session.page?.pendingRequests.length ?? 0) === 0 &&
				session.queuedMessages.length === 0 &&
				!currentProviderExit(session) && (
					<WorkUnfinishedBar
						profile={chatUnfinishedProfile}
						agentId={agent.id}
					/>
				)}
			{reviewAction}
			{shutdown ? (
				<WorkQuietLine slot="work-resting">{shutdown}</WorkQuietLine>
			) : (
				<ChatComposer
					session={session}
					disabled={lostThread}
					attachmentTarget={attachmentTarget}
					runtimeRepair={runtimeRepair}
					launchSelection={launchSelection}
					{...composer}
					placeholder={composerPlaceholder}
					ariaLabel={composerLabel}
					hint={composerHint}
				/>
			)}
		</AgentChatTranscript>
	);
}

function NativeUnfinishedBar({
	agent,
	state,
	held,
}: {
	readonly agent: Agent;
	readonly state: AgentDisplayState;
	readonly held?: ReactNode;
}) {
	const needed = useWorkNeedsSignIn(agent);
	const restingAfterFailure = useAgentAttention((s) =>
		Boolean(s.restingAfterFailure[agent.id]),
	);
	const profile = agentManagerBackendProfileId(agent);
	if (
		held ||
		!profile ||
		needed.signIn ||
		restingAfterFailure ||
		!displayStateAllowsUnfinished(state)
	) {
		return null;
	}
	return <WorkUnfinishedBar profile={profile} agentId={agent.id} />;
}

function WorkNativeConversation({
	agent,
	firstMessage,
	paneId,
	onOpenLargeWindow,
	composerPlaceholder,
	composerLabel,
	composerHint,
	forceTerminal,
	onShowTerminal,
	hideRequestCards,
	focusTerminalToken,
	onTranscriptReadable,
}: {
	agent: Agent;
	firstMessage?: FirstMessage;
	paneId?: string;
	onOpenLargeWindow?: () => void;
	composerPlaceholder?: string;
	composerLabel?: string;
	composerHint?: string;
	forceTerminal: boolean;
	onShowTerminal?: () => void;
	hideRequestCards: boolean;
	focusTerminalToken?: number;
	onTranscriptReadable?: (readable: boolean | undefined) => void;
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
	const focusedToken = useRef<number | undefined>(undefined);
	// The agent's own model, effort and permissions, with or without a pane of
	// it (#4171). An ended conversation offers none, so it reads none.
	const { launch, project, accounts, busy } = useWorkLaunchSelection(
		agent,
		state !== "exited",
	);
	const launchSelection = useTerminalLaunchSelectionOwner(agent, {
		launch,
		project,
		accounts,
		busy,
	});
	// A signed-out provider takes no prompt: the composer's place offers inline
	// recovery actions instead of leaving a dead-end text line.
	const held =
		state === "signedOut" ? (
			<WorkSignedOutBar
				agent={agent}
				onShowTerminal={onShowTerminal}
				onOpenLargeWindow={onOpenLargeWindow}
			/>
		) : undefined;
	const terminalForced = forceTerminal && state !== "exited";
	const content = record && !(terminalForced && !onTranscriptReadable) ? (
		<WorkNativeTranscript
			key={`${record.source.conversationId}:${record.terminalEpoch}`}
			agent={agent}
			firstMessage={firstMessage}
			record={record}
			state={state}
			chat={chat}
			held={held}
			paneId={paneId}
			launchSelection={launchSelection}
			onOpenLargeWindow={onOpenLargeWindow}
			composerPlaceholder={composerPlaceholder}
			composerLabel={composerLabel}
			composerHint={composerHint}
			onShowTerminal={onShowTerminal}
			hideRequestCards={hideRequestCards}
			focusTerminalToken={focusTerminalToken}
			forceTerminal={terminalForced}
			focusedToken={focusedToken}
			onTranscriptReadable={onTranscriptReadable}
		/>
	) : (
		<>
			{state === "exited" ? (
				<>
					<NativeUnfinishedBar agent={agent} state={state} held={held} />
					<WorkEndedSession agent={agent} paneId={paneId} firstMessage={firstMessage} />
				</>
			) : (
				<>
					<WorkTerminal
						agent={agent}
						paneId={paneId}
						focusTerminalToken={focusTerminalToken}
						focusedToken={focusedToken}
					/>
					<NativeUnfinishedBar agent={agent} state={state} held={held} />
				</>
			)}
			<WorkContinuedNote agent={agent} />
			{state !== "exited" && firstMessage?.reviewAction}
			{held}
		</>
	);
	return (
		<>
			{state !== "exited" && state !== "connecting" && state !== "unknown" && <GeminiExtensionNotice agent={agent} />}
			{content}
		</>
	);
}

function WorkNativeTranscript({
	agent,
	firstMessage,
	record,
	state,
	chat,
	held,
	paneId,
	launchSelection,
	onOpenLargeWindow,
	composerPlaceholder,
	composerLabel,
	composerHint,
	onShowTerminal,
	hideRequestCards,
	focusTerminalToken,
	forceTerminal,
	focusedToken,
	onTranscriptReadable,
}: {
	agent: Agent;
	firstMessage?: FirstMessage;
	record: NativeConversationRecordV1;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** In the composer's place while the provider takes no prompt. */
	held?: ReactNode;
	paneId?: string;
	/** The agent's launch pills; none for a runtime no backend keeps. */
	launchSelection?: AgentLaunchSelectionSurface;
	onOpenLargeWindow?: () => void;
	composerPlaceholder?: string;
	composerLabel?: string;
	composerHint?: string;
	onShowTerminal?: () => void;
	hideRequestCards: boolean;
	focusTerminalToken?: number;
	forceTerminal: boolean;
	focusedToken: RefObject<number | undefined>;
	onTranscriptReadable?: (readable: boolean | undefined) => void;
}) {
	const { ownerKey, snapshot, readFailure, livePending } = chat;
	const live = record.kind === "live" ? record : undefined;
	const rehost = usePaneRehost(agent, paneId);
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
	const endedSession = (
		<WorkEndedSession agent={agent} paneId={paneId} firstMessage={firstMessage} belowTranscript={shown === true} />
	);
	const readable = live && shown !== "reading" ? !!page && shown === true : undefined;
	useEffect(() => {
		onTranscriptReadable?.(readable);
		return () => onTranscriptReadable?.(undefined);
	}, [onTranscriptReadable, readable]);
	if (!page || shown !== true || (live && forceTerminal)) {
		const pending = shown === "reading";
		if (live) {
			return (
				<>
					<WorkTerminal
						agent={agent}
						paneId={paneId}
						pending={pending && !forceTerminal}
						focusTerminalToken={focusTerminalToken}
						focusedToken={focusedToken}
					/>
					<WorkContinuedNote agent={agent} />
					<NativeUnfinishedBar agent={agent} state={state} held={held} />
					{firstMessage?.reviewAction}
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
				<NativeUnfinishedBar agent={agent} state={state} held={held} />
				{endedSession}
			</>
		);
	}
	const composer = workPromptRecord(record, state);
	const prompt = live ? (
		<>
			<WorkContinuedNote agent={agent} />
			<NativeUnfinishedBar agent={agent} state={state} held={held} />
			{composer && firstMessage && <WorkFirstDraftOnWake agent={agent} {...firstMessage} />}
			{firstMessage?.reviewAction}
			{held ??
				(composer && (
					<NativeAgentChatComposer
						agent={agent}
						runtime={composer.runtime}
						state={state}
						chat={chat}
						rehost={rehost}
						launchSelection={launchSelection}
						onContinueInTerminal={onShowTerminal ?? onOpenLargeWindow}
						placeholder={composerPlaceholder}
						ariaLabel={composerLabel}
						hint={composerHint}
						hideRequestCards={hideRequestCards}
					/>
				))}
		</>
	) : (
		<KeptClear>
			<NativeUnfinishedBar agent={agent} state={state} held={held} />
			{endedSession}
		</KeptClear>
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
		<ChatComposerPlace>
			<div
				data-slot={slot}
				className="mx-auto flex min-h-7 max-w-3xl flex-wrap items-center gap-1.5 px-1 text-[0.85em] text-muted-foreground"
			>
				{children}
			</div>
		</ChatComposerPlace>
	);
}

/** Inline recovery controls in the composer's place when a native terminal
 * agent is signed out: sign the current login in again, or switch accounts. */
function WorkSignedOutBar({
	agent,
	onShowTerminal,
	onOpenLargeWindow,
}: {
	agent: Agent;
	onShowTerminal?: () => void;
	onOpenLargeWindow?: () => void;
}) {
	const signIn = useWorkAgentSignIn(agent);
	const openAccount = useContext(OpenWorkAccount);
	const chooseAccount = supportsAccounts(agent.provider) ? openAccount : undefined;
	const runSignIn = signIn
		? () => {
				void signIn.open();
			}
		: onShowTerminal ?? onOpenLargeWindow ?? (() => revealAgent(agent.id));
	return (
		<WorkQuietLine slot="work-signed-out">
			<span role="status" className="shrink-0">
				{t("agents.status.signedOut")}
			</span>
			<Button
				type="button"
				size="xs"
				variant="attention"
				className="shrink-0"
				onClick={runSignIn}
			>
				{t("agents.row.signInExit")}
			</Button>
			{chooseAccount && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					className={`${CHAT_QUIET_LABEL} shrink-0`}
					onClick={chooseAccount}
				>
					{t("agents.chat.recovery.chooseAccount")}
				</Button>
			)}
		</WorkQuietLine>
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
function WorkEndedSession({ agent, paneId, firstMessage, belowTranscript }: {
	agent: Agent;
	paneId?: string;
	firstMessage?: FirstMessage;
	belowTranscript?: boolean;
}) {
	const { recovery, signInRequired } = useWorkEndedRecovery(agent, paneId);
	const fileContext = useWorkAgentFileContext(agent);
	const shutdown = providerShutdownMessage(agent.provider);
	const { restingSinceMs } = recovery;
	const crashed = exitedOnItsOwn(useNeedsPerson().get(agent.id));
	const failed = useAgentAttention((facts) => (crashed ? undefined : facts.restingAfterFailure[agent.id]));
	const line = shutdown ?? (restingSinceMs !== undefined && (
		<span>
			{failed && (
				<>
					<span className={failed === "limit" ? "text-status-warn" : "text-status-error"}>
						{t(failed === "limit" ? "agents.status.limitReached" : "agents.chat.lifecycle.turn_failed")}
					</span>
					{" · "}
				</>
			)}
			{t("work.conversation.resting", { time: momentLabel(restingSinceMs, Date.now()) })}
		</span>
	));
	const status = (
		<StructuredTerminalRecoveryStatus
			error="session_exited"
			attachRecovery={recovery}
			signInRequired={signInRequired}
			renderResting={shutdown || firstMessage ? () => (
				<div className="mt-auto">
					{belowTranscript ? (
						<p
							data-slot="work-resting"
							className="mx-auto flex min-h-7 max-w-3xl items-center px-2.5 text-[0.85em] text-muted-foreground @2xl/chat:px-4"
						>
							{line}
						</p>
					) : (
						<WorkQuietLine slot="work-resting">{line}</WorkQuietLine>
					)}
					{!shutdown && firstMessage && (
						<WorkWriteFirst
							{...firstMessage}
							agentId={agent.id}
							fileContext={fileContext}
							placement={belowTranscript ? "transcript" : "status"}
						/>
					)}
				</div>
			) : undefined}
		/>
	);
	return restingSinceMs === undefined ? <>{firstMessage?.reviewAction}{status}</> : status;
}

/** The pane's renderer, with a separate surface and no pane ownership. Never
 * start another session or infer a binding from a project or session ID. */
function WorkTerminal({
	agent,
	paneId,
	pending = false,
	focusTerminalToken,
	focusedToken,
}: {
	agent: Agent;
	paneId?: string;
	pending?: boolean;
	focusTerminalToken?: number;
	/** The request this column last answered; it outlives a terminal mounted anew. */
	focusedToken: RefObject<number | undefined>;
}) {
	const { recovery } = useWorkEndedRecovery(agent, paneId);
	const target = agentSessionWindowTarget(agent);
	const containerRef = useRef<HTMLDivElement>(null);
	// Do not attach and resize a live terminal for a fast first read. A slow
	// read still gives the person the session, even if it never resolves.
	const [waiting, setWaiting] = useState(pending);
	useEffect(() => {
		if (!pending) return;
		const timer = window.setTimeout(() => setWaiting(false), 150);
		return () => window.clearTimeout(timer);
	}, [pending]);
	const focusTerminalInput = useCallback(() => {
		if (focusTerminalToken === undefined) return;
		// Mounted anew, it takes the keyboard back only if nothing else has it.
		const active = document.activeElement;
		if (focusedToken.current === focusTerminalToken && active && active !== document.body) return;
		const input = containerRef.current?.querySelector<HTMLElement>(
			`[${TERMINAL_INPUT_ATTRIBUTE}]:not([disabled])`,
		);
		if (!input) return;
		focusedToken.current = focusTerminalToken;
		input.focus({ preventScroll: true });
	}, [focusTerminalToken, focusedToken]);
	useEffect(() => {
		if (pending && waiting) return;
		focusTerminalInput();
	}, [pending, waiting, focusTerminalInput]);
	if (pending && waiting) return <PanelStatus role="status">{t("common.loading")}</PanelStatus>;
	if (target?.kind !== "terminal") {
		return <PanelStatus role="status">{t("agents.chat.error.runtimeUnavailable")}</PanelStatus>;
	}
	const { binding } = target;
	return (
		<div
			ref={containerRef}
			data-slot="work-terminal"
			className="relative min-h-0 min-w-0 flex-1"
		>
			<TerminalView
				key={binding.sessionId}
				sessionId={binding.sessionId}
				surfaceId={`work-terminal:${agent.id}`}
				providerHint={agent.provider}
				kind={agent.sessionKind}
				binding={binding}
				runtimeWorkingDirectory={agent.worktreePath}
				attachRecovery={recovery}
				onFirstPaint={focusTerminalInput}
			/>
		</div>
	);
}
