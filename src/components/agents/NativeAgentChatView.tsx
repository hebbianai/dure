import { AgentTeamLine } from "@/components/agents/AgentTeamLine";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { NativeAgentBackgroundWork } from "@/components/agents/NativeAgentBackgroundWork";
import { NativeAgentChatComposer } from "@/components/agents/NativeAgentChatComposer";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { PanelStatus } from "@/components/common/PanelStatus";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { NativeAgentRehostSurface } from "@/lib/agents/agentRehostSurface";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { backgroundWorkSession } from "@/lib/agents/chat/backgroundWork";
import type { LiveNativeConversationRecordV1 } from "@/lib/agents/nativeConversationView";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

/** The conversation view of a native terminal Agent: the provider transcript,
 * with the tool calls between its messages as collapsed bursts, rendered with
 * the shared chat rows, plus the shared native composer. The terminal stays
 * mounted underneath and owns everything else the transcript cannot show
 * (other prompts, slash commands, trust prompts). The pane owns the runtime
 * state (`chat`) and the draft lives in the shared chat draft store, so
 * neither is lost when this view unmounts. */
export function NativeAgentChatView({
	agent,
	record,
	state,
	chat,
	shown,
	paneId,
	launchSelection,
	rehostSurface,
	onContinueInTerminal,
}: {
	agent: Agent;
	record: LiveNativeConversationRecordV1;
	state: AgentDisplayState;
	chat: NativeAgentChatState;
	/** The pane is its group's shown tab. */
	shown?: boolean;
	/** The pane that presents the agent in this window, if any. */
	paneId?: string;
	/** The launch pills the composer shows in the toolbar's place. */
	launchSelection?: AgentLaunchSelectionSurface;
	/** Mirrored pre-update Host rehost strip for a large window. */
	rehostSurface?: NativeAgentRehostSurface;
	onContinueInTerminal(): void;
}) {
	// The desktop reads background work for its own managed sessions; for a
	// provider without readable records it answers an empty list.
	const backgroundWorkTarget = backgroundWorkSession(agent.runtimeBinding);
	const { ownerKey, snapshot, readFailure, livePending } = chat;
	const { runtime } = record;
	// The pane keeps the conversation's read, so showing the view again at
	// the same cursor reuses it.
	const { page, older } = useNativeAgentTranscriptPage({
		source: record.source,
		ownerKey,
		snapshot,
		terminalEpoch: record.terminalEpoch,
		turnCompletedCount: runtime.turnCompletedCount,
		working: record.working,
		busy: runtime.activity === "working",
		shown,
		pending: livePending,
	});

	return (
		<section
			aria-label={t("agents.nativeChat.conversation")}
			className="@container/chat absolute inset-0 flex min-h-0 flex-col bg-surface-terminal text-sm leading-relaxed"
		>
			{page === undefined && !readFailure ? (
				<PanelStatus role="status">{t("common.loading")}</PanelStatus>
			) : page ? (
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
			) : (
				<PanelStatus role="alert">
					{t("agents.nativeChat.transcriptUnavailable")}
				</PanelStatus>
			)}
			{backgroundWorkTarget ? (
				<NativeAgentBackgroundWork
					workspaceId={backgroundWorkTarget.workspaceId}
					sessionId={backgroundWorkTarget.sessionId}
					active={
						runtime.lifecycle === "running" && runtime.activity === "working"
					}
				/>
			) : null}
			<AgentTeamLine agentId={agent.id} />
			<NativeAgentChatComposer
				agent={agent}
				runtime={runtime}
				state={state}
				chat={chat}
				paneId={paneId}
				launchSelection={launchSelection}
				rehostSurface={rehostSurface}
				notices={
					page &&
					readFailure && (
						<ChatAlert className="mb-2 items-center">
							<span className="min-w-0 flex-1">
								{t("agents.nativeChat.transcriptUnavailable")}
							</span>
						</ChatAlert>
					)
				}
				onContinueInTerminal={onContinueInTerminal}
			/>
		</section>
	);
}
