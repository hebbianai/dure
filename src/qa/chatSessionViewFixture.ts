import type {
	AgentChatProviderResume,
	AgentChatSessionView,
} from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelineActiveTurnV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineFailureV1 } from "@/lib/agents/chat/turnFailureReason";

/** Who a probe's fixture Chat session is. */
interface QaChatIdentity {
	agentId: string;
	backendProfileId: string;
	interactionSessionId: string;
}

const noop = async () => {};

/** A ready Claude Chat session showing `rows`, with `activeTurn` running
 * or the store's `latestFailure` when given, for a probe that draws the real
 * chat surface on the real tokens in WKWebView. Nothing runs behind it: no
 * backend, provider or submission. */
export function qaChatSessionView({
	identity,
	rows,
	providerResume,
	activeTurn,
	latestFailure,
}: {
	identity: QaChatIdentity;
	rows: AgentTimelineRowV1[];
	providerResume?: AgentChatProviderResume;
	activeTurn?: AgentTimelineActiveTurnV1;
	latestFailure?: AgentTimelineFailureV1;
}): AgentChatSessionView {
	return {
		draftIdentity: identity,
		phase: "ready",
		activeTurn,
		reconnecting: false,
		sending: false,
		savingGoal: false,
		retryTurnAvailable: false,
		interrupting: false,
		loadingOlder: false,
		queuedMessages: [],
		providerResume,
		page: {
			binding: {
				schemaVersion: 1,
				interactionSessionId: identity.interactionSessionId,
				agentId: identity.agentId,
				providerId: "claude",
				executionProfile: { kind: "provider_default" },
				providerConversationRef: "qa-claude-session",
				runtime: { runtimeGeneration: "qa-runtime", providerEpoch: "qa-query" },
				timelineEpoch: "qa-timeline",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
			rows,
			liveText: [],
			pendingRequests: [],
			activeTurn: activeTurn ?? null,
			recovery: null,
			latestFailure: latestFailure ?? null,
			goal: null,
			finalCursor: { epoch: "qa-timeline", sequence: rows.length },
			hasMore: false,
		},
		putGoal: async () => true,
		retryConnection: () => {},
		loadOlder: noop,
		readProviderHistory: async () => null,
		send: noop,
		retryTurn: noop,
		editRetryableTurn: async () => undefined,
		answerPending: noop,
		interrupt: noop,
		resumeProvider: noop,
		dismissActionError: () => {},
		loadMoreQueued: noop,
		queueMessage: noop,
		steerOrQueue: async () => "queued",
		dequeueMessage: async () => "",
	};
}
