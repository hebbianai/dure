// The folded steps of the turn that answers the person, above the agent's
// line or its answer in their conversation (#2967): the Chat's own fold,
// read from the agent's own conversation as the Work column reads it.
import { useMemo } from "react";
import { ChatToolBurst } from "@/components/agents/chat/ChatToolBurst";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { type NativeAgentChatState, useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import type { TimelineExtraRow } from "@/components/team/TeamTimeline";
import { useStoreAgent, useWorkAgentSteps } from "@/components/work/useWorkAgentSteps";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationTypes";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import { type NativeConversationRecordV1, nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import type { TeamListedConversation } from "@/lib/team/teamModel";
import { latestTurnSteps } from "@/lib/work/agentTurnSteps";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The row of the conversation's timeline that holds the fold, where it has
 * one. A new place is a new row, so a fold moved above the answer is closed. */
export function useWorkAgentStepsRow(listed: TeamListedConversation): TimelineExtraRow | undefined {
	const steps = useWorkAgentSteps(listed);
	const agentId = steps?.agentId;
	const beforeSeq = steps?.place.at === "before" ? steps.place.seq : undefined;
	return useMemo(
		() =>
			agentId === undefined
				? undefined
				: {
						key: `agent-steps:${beforeSeq ?? "end"}`,
						...(beforeSeq !== undefined ? { beforeSeq } : {}),
						content: <WorkAgentSteps agentId={agentId} />,
					},
		[agentId, beforeSeq],
	);
}

function WorkAgentSteps({ agentId }: { agentId: string }) {
	const agent = useStoreAgent(agentId);
	if (!agent) return null;
	const target = agentSessionWindowTarget(agent);
	return target?.kind === "chat" ? (
		<ChatAgentSteps agent={agent} profile={target.profile} />
	) : (
		<NativeAgentSteps agent={agent} />
	);
}

function ChatAgentSteps({ agent, profile }: { agent: Agent; profile: AgentStructuredInteractionProfileV1 }) {
	// The window's shared lease on the session, as the pane and Work column.
	const session = useAgentChatSession(agent.id, profile);
	return <StepsFold page={session.page} />;
}

function NativeAgentSteps({ agent }: { agent: Agent }) {
	// Read as the Work column reads the provider transcript, under the same
	// owner key, so both show one conversation.
	const { runtime, state } = useNativeAgentResponseState(agent);
	const chat = useNativeAgentChatState(nativeAgentChatOwnerKey(agent), nativeAgentChatRest({ runtime, state }));
	const record = nativeConversationRecord(agent, runtime, state);
	return record ? (
		<NativeTranscriptSteps
			key={`${record.source.conversationId}:${record.terminalEpoch}`}
			record={record}
			chat={chat}
		/>
	) : null;
}

function NativeTranscriptSteps({
	record,
	chat,
}: {
	record: NativeConversationRecordV1;
	chat: NativeAgentChatState;
}) {
	const live = record.kind === "live" ? record : undefined;
	const { page } = useNativeAgentTranscriptPage({
		source: record.source,
		ownerKey: chat.ownerKey,
		snapshot: chat.snapshot,
		terminalEpoch: record.terminalEpoch,
		turnCompletedCount: live?.runtime.turnCompletedCount,
		working: live?.working ?? false,
		busy: live?.runtime.activity === "working",
		pending: live ? chat.livePending : undefined,
	});
	return <StepsFold page={page ?? undefined} />;
}

function StepsFold({ page }: { page: Pick<AgentTimelinePageV1, "rows" | "activeTurn"> | undefined }) {
	const steps = useMemo(() => (page ? latestTurnSteps(page) : undefined), [page]);
	if (!steps) return null;
	return (
		<div data-slot="work-agent-steps" className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 pt-2">
			<div className="col-start-2 min-w-0">
				<ChatToolBurst key={steps.key} rows={steps.rows} shimmerToolKey={steps.runningKey} />
			</div>
		</div>
	);
}
