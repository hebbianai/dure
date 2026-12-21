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
import { type AgentTurnStepsOf, turnSteps } from "@/lib/work/agentTurnSteps";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The row of the conversation's timeline that holds the fold, where it has
 * one. A new place is a new row: the timeline follows a fold that a new
 * message moved, and a fold moved above the answer is closed. */
export function useWorkAgentStepsRow(listed: TeamListedConversation): TimelineExtraRow | undefined {
	const steps = useWorkAgentSteps(listed);
	const agentId = steps?.agentId;
	const beforeSeq = steps?.place.at === "before" ? steps.place.seq : undefined;
	const after = steps?.place.at === "end" ? steps.place.after : undefined;
	return useMemo(
		() =>
			agentId === undefined
				? undefined
				: beforeSeq !== undefined
					? {
							key: `agent-steps:before:${beforeSeq}`,
							beforeSeq,
							content: <WorkAgentSteps agentId={agentId} of="answer" />,
						}
					: {
							key: `agent-steps:after:${after ?? "none"}`,
							content: <WorkAgentSteps agentId={agentId} of="running" />,
						},
		[agentId, beforeSeq, after],
	);
}

function WorkAgentSteps({ agentId, of }: { agentId: string; of: AgentTurnStepsOf }) {
	const agent = useStoreAgent(agentId);
	if (!agent) return null;
	const target = agentSessionWindowTarget(agent);
	return target?.kind === "chat" ? (
		<ChatAgentSteps agent={agent} profile={target.profile} of={of} />
	) : (
		<NativeAgentSteps agent={agent} of={of} />
	);
}

function ChatAgentSteps({
	agent,
	profile,
	of,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	of: AgentTurnStepsOf;
}) {
	// The window's shared lease on the session, as the pane and Work column.
	const session = useAgentChatSession(agent.id, profile);
	return <StepsFold page={session.page} of={of} />;
}

function NativeAgentSteps({ agent, of }: { agent: Agent; of: AgentTurnStepsOf }) {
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
			of={of}
		/>
	) : null;
}

function NativeTranscriptSteps({
	record,
	chat,
	of,
}: {
	record: NativeConversationRecordV1;
	chat: NativeAgentChatState;
	of: AgentTurnStepsOf;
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
	return <StepsFold page={page ?? undefined} of={of} />;
}

function StepsFold({
	page,
	of,
}: {
	page: Pick<AgentTimelinePageV1, "rows" | "activeTurn"> | undefined;
	of: AgentTurnStepsOf;
}) {
	const steps = useMemo(() => (page ? turnSteps(page, of) : undefined), [page, of]);
	if (!steps) return null;
	return (
		<div data-slot="work-agent-steps" className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 pt-2">
			<div className="col-start-2 min-w-0">
				<ChatToolBurst key={steps.key} rows={steps.rows} shimmerToolKey={steps.runningKey} />
			</div>
		</div>
	);
}
