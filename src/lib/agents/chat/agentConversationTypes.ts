import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import type { Provider } from "@/lib/agents/providerContracts";
import type {
	AgentTimelineFailureV1,
	TurnFailureReason,
} from "./turnFailureReason";

export interface AgentProviderRuntimeFenceV1 {
	runtimeGeneration: string;
	providerEpoch: string;
}

export type AgentExecutionProfileV1 =
	| { kind: "provider_default" }
	| {
			kind: "credential_reference";
			reference_id: string;
			credential_generation: string | null;
	  };

export interface AgentInteractionBindingV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	agentId: string;
	providerId: string;
	executionProfile: AgentExecutionProfileV1;
	providerConversationRef: string | null;
	runtime: AgentProviderRuntimeFenceV1;
	timelineEpoch: string;
	bindingRevision: number;
	historyComplete: boolean;
	createdAtMs: number;
	updatedAtMs: number;
}

export interface AgentTimelineCursorV1 {
	epoch: string;
	sequence: number;
}

export interface AgentTimelineReadRequestV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	direction: "after" | "before" | "tail";
	cursor: AgentTimelineCursorV1 | null;
	limit: number;
}

export type AgentTimelineLifecycleStateV1 =
	| "session_ready"
	| "session_failed"
	| "session_exited"
	| "turn_started"
	| "turn_completed"
	| "turn_failed"
	| "turn_canceled";

export type AgentTimelineToolStateV1 =
	| "running"
	| "completed"
	| "failed"
	| "canceled";

/** Where the bytes of an image attached to a person's message are read
 * from: the provider transcript the message was read from (one of its
 * attachments, `ProviderTranscriptAttachmentV1`), or a file the composer
 * saved for the message to reference (`buildPromptWithAttachments`). */
export type MessageImageSourceV1 =
	| {
			kind: "provider_transcript";
			provider: string;
			conversationId: string;
			record: number;
			index: number;
	  }
	| { kind: "chat_attachment"; path: string };

export interface MessageImageV1 {
	source: MessageImageSourceV1;
	/** The pixel size its header names, so its place is held before its
	 * bytes arrive; unknown for a file the composer saved. */
	size?: { width: number; height: number };
	/** The number of the `[Image #N]` token that stands for it in the
	 * message text. */
	pasteId?: number;
}

/** What became of a child Run that its parent hears about. */
export type ChildOutcomeV1 =
	| "turn_completed"
	| "input_required"
	| "dialog_open"
	| "held_prompts"
	| "approval_required"
	| "error"
	| "exited"
	| "session_ended"
	| "stopped";

/** One child's part in Dure's notice. */
export interface AgentNoticePartV1 {
	/** The child Agent, when its backend recorded it. */
	agentId: string | null;
	/** The name the Run was started under. */
	name: string;
	outcome: ChildOutcomeV1;
}

/** Dure's notice of what became of the Runs the agent started
 * (`agent_conversation.read.v8`). The client words its title from the
 * parts. */
export interface AgentChildResultsNoticeV1 {
	kind: "child_results";
	parts: readonly AgentNoticePartV1[];
	/** Names what the notice holds; withdrawing it names the one seen. */
	revision: string;
}

/** An agent on another backend: this computer's profile of that backend, and
 * the agent's ID and Run name there. Text from another machine, to show. */
interface AgentNoticeRemoteSenderV1 {
	profileId: string;
	agentId: string;
	name?: string;
}

/** Who a remote message is from: a label of the backend's own words, and the
 * agent on another backend its link read. A relayed sender is a claim, by
 * label alone. */
export interface AgentNoticeSenderV1 {
	label: string;
	remote?: AgentNoticeRemoteSenderV1;
}

/** Dure's notice of a message an agent on another backend left for the
 * agent (#1799, `agent_conversation.read.v9`). */
export interface AgentRemoteMessageNoticeV1 {
	kind: "remote_message";
	sender: AgentNoticeSenderV1;
	revision: string;
}

/** Dure's notice that the conversation moved to another account, which
 * continues the turn a stop ended (#2790, `agent_conversation.read.v10`):
 * why, when the app knows the reason. It names no account; only the
 * provider, when the move went on with another one (#2857). */
export interface AgentAccountMoveNoticeV1 {
	kind: "account_move";
	stoppedBy?: TurnFailureReason;
	provider?: Provider;
	/** The provider that move left; none in a notice an older Dure wrote. */
	fromProvider?: Provider;
	revision: string;
}

/** What Dure asked or told the agent by itself, in one sentence of the
 * app's: to repeat the answer of a cloud turn Dure lost contact with
 * (#4436), or that its last turn was cut off (#3099). */
export interface AgentPlainNoticeV1 {
	kind: "lost_answer" | "cut_turn";
	revision: string;
}

/** A notice of a kind this app doesn't know, which a later backend wrote:
 * what it says, in the backend's one English sentence. */
export interface AgentOtherNoticeV1 {
	kind: "other";
	summary: string;
	revision: string;
}

/** Dure's own notice in a conversation: the agent reads it as input, and a
 * person sees it as Dure's, never as their own message. */
export type AgentNoticeV1 =
	| AgentChildResultsNoticeV1
	| AgentRemoteMessageNoticeV1
	| AgentAccountMoveNoticeV1
	| AgentPlainNoticeV1
	| AgentOtherNoticeV1;

export type AgentTimelineItemBodyV1 =
	| {
			type: "lifecycle";
			state: AgentTimelineLifecycleStateV1;
			detail: string | null;
	  }
	| {
			type: "message";
			role: "user" | "assistant";
			markdown: string;
			/** What the person attached, where the client holds it: a provider
			 * transcript this desktop read the message from. */
			images?: readonly MessageImageV1[];
	  }
	| {
			/** Dure's notice, which the agent read as input. */
			type: "notice";
			notice: AgentNoticeV1;
			markdown: string;
	  }
	| { type: "goal_continuation"; objective: string; goalRevision: number }
	| {
			/** Dure's own prompt telling a terminal agent to read its inbox. The
			 * client holds it: it comes from the provider transcript the rows
			 * were read from, and who wrote what from the agent's backend. */
			type: "inbox_wake";
			agentId: string;
			reference: string;
			messages: number;
	  }
	| {
			/** The provider compacted the conversation here, and this is the
			 * summary the agent goes on from: empty when the provider recorded
			 * none. A terminal agent's comes from its transcript
			 * (`ConversationSummaryOriginV1`), a Chat agent's from the
			 * timeline's evidence of that kind (`readConversationSummary`). */
			type: "conversation_summary";
			markdown: string;
			trigger?: "manual" | "auto";
			command?: string;
	  }
	| {
			type: "queued_input";
			state: AgentQueuedTurnStateV1;
			/** The queued text, where the client holds it: a terminal agent's
			 * message its own prompt queued during a turn. */
			markdown?: string;
	  }
	| {
			type: "pending_answer";
			idempotencyKey: string;
			request: AgentPendingRequestV1;
			answer: unknown;
	  }
	| { type: "reasoning"; text: string }
	| {
			type: "tool";
			toolCallId: string;
			name: string;
			state: AgentTimelineToolStateV1;
			input: unknown | null;
			output: unknown | null;
	  }
	| { type: "tool_input"; jsonText: string }
	| { type: "plan"; value: unknown }
	| { type: "error"; code: string; message: string }
	| {
			type: "history_boundary";
			reason: string;
			requestedAfterProviderSequence: number;
			droppedThroughProviderSequence: number;
	  }
	| {
			type: "provider_evidence";
			namespace: string;
			kind: string;
			value: unknown;
	  };

interface AgentTimelineItemV1 {
	itemId: string;
	turnId: string | null;
	clientMessageId: string | null;
	providerMessageId: string | null;
	body: AgentTimelineItemBodyV1;
	createdAtMs: number;
}

export interface AgentTimelineRowV1 {
	cursor: AgentTimelineCursorV1;
	item: AgentTimelineItemV1;
}

export interface AgentTimelineLiveTextV1 {
	streamId: string;
	itemId: string;
	kind: "assistant" | "reasoning" | "tool_input";
	text: string;
	turnId: string | null;
	clientMessageId: string | null;
	providerMessageId: string;
	updatedAtMs: number;
}

export interface AgentPendingRequestV1 {
	interactionSessionId: string;
	runtime: AgentProviderRuntimeFenceV1;
	request: {
		requestId: string;
		kind: "permission" | "question";
		turnId: string | null;
		clientMessageId: string;
		payload: unknown;
		createdAtMs: number;
	};
}

export interface AgentTimelineActiveTurnV1 {
	turnId: string;
	clientMessageId: string;
}

export type AgentGoalStatusV1 = "active" | "paused" | "complete" | "failed";

export interface AgentGoalRecordV1 {
	schemaVersion: 1;
	agentId: string;
	revision: number;
	objective: string;
	status: AgentGoalStatusV1;
	detail: string | null;
	activationCursor: AgentTimelineCursorV1;
	createdAtMs: number;
	updatedAtMs: number;
}

export interface AgentGoalUpdateV1 {
	objective: string;
	status: AgentGoalStatusV1;
	expectedRevision: number;
}

export interface AgentGoalPutRequestV1 extends AgentGoalUpdateV1 {
	schemaVersion: 1;
	agentId: string;
	idempotencyKey: string;
	detail: string | null;
}

export type AgentQueuedTurnStateV1 = "queued" | "dispatched" | "canceled";

export interface AgentStartTurnIntentV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	runtime: AgentProviderRuntimeFenceV1;
	turnId: string;
	clientMessageId: string;
	input: string;
	requestedAtMs: number;
}

export interface AgentContinueTurnRequestV1 {
	intent: AgentStartTurnIntentV1;
	expectedCursor: AgentTimelineCursorV1;
}

export interface AgentQueuedTurnRecordV1 {
	intent: AgentStartTurnIntentV1;
	state: AgentQueuedTurnStateV1;
	timelineCursor: AgentTimelineCursorV1;
}

export interface AgentInputReadRequestV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	clientMessageId: string;
}

export type AgentInputObservationV1 =
	| {
			kind: "queued";
			intent: AgentStartTurnIntentV1;
			state: "queued" | "dispatched" | "canceled";
	  }
	| {
			kind: "turn";
			intent: AgentStartTurnIntentV1;
			state: "prepared" | "accepted" | "failed" | "uncertain";
	  };

export interface AgentTimelinePageV1 {
	place?: { kind: "cloud" };
	/** Absent unless the Agent's provider refuses every Stop. */
	stops?: false;
	/** How many private details Dure took out of a message before its cloud
	 * got it, by the message's ID. Absent from a backend that does not say. */
	privateDetailsOmitted?: Readonly<Record<string, number>>;
	binding: AgentInteractionBindingV1;
	rows: AgentTimelineRowV1[];
	liveText: AgentTimelineLiveTextV1[];
	pendingRequests: AgentPendingRequestV1[];
	activeTurn: AgentTimelineActiveTurnV1 | null;
	latestFailure: AgentTimelineFailureV1 | null;
	recovery: RecoveryObservation | null;
	goal: AgentGoalRecordV1 | null;
	queuedInputs?: AgentQueuedInputPageV1;
	finalCursor: AgentTimelineCursorV1;
	hasMore: boolean;
}

/** A page without the text its running turn is still writing. */
export type AgentTimelineSettledPageV1 = Omit<AgentTimelinePageV1, "liveText">;

export interface AgentQueuedInputV1 {
	clientMessageId: string;
	sequence: number;
	preview: string;
	/** Dure's notice this input is, from a backend with typed notices. */
	notice?: AgentNoticeV1;
}

export interface AgentQueuedInputPageV1 {
	interactionSessionId: string;
	inputs: AgentQueuedInputV1[];
	nextAfter: number | null;
}

export interface AgentQueueReadRequestV1 {
	schemaVersion: 1;
	interactionSessionId: string;
	afterSequence: number;
}

export type AgentTimelineReadV1 =
	| { type: "page"; page: AgentTimelinePageV1 }
	| { type: "reset"; binding: AgentInteractionBindingV1; reason: string };
