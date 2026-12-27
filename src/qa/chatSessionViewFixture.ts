import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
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
const NO_LIVE_TEXT: ReturnType<AgentChatSessionView["liveText"]["read"]> = [];

/** The launch selection of the pane a probe draws, which owns its model
 * pills and the failure's model offer. A probe never changes launch
 * settings. */
export function qaLaunchSelection(
	ownerKey: string,
	patch: Partial<AgentRuntimeLaunchSelectionView> = {},
): AgentRuntimeLaunchSelectionView {
	return {
		ownerKey,
		loaded: true,
		hydrationError: false,
		model: null,
		effort: null,
		permissionMode: "default",
		switching: false,
		error: null,
		switchSelection: async () => {
			throw new Error("A QA probe does not change launch settings");
		},
		retryHydration: () => {},
		dismissError: () => {},
		...patch,
	};
}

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
			pendingRequests: [],
			activeTurn: activeTurn ?? null,
			recovery: null,
			latestFailure: latestFailure ?? null,
			goal: null,
			finalCursor: { epoch: "qa-timeline", sequence: rows.length },
			hasMore: false,
		},
		putGoal: async () => true,
		liveText: { subscribe: () => () => {}, read: () => NO_LIVE_TEXT },
		retryConnection: () => {},
		loadOlder: noop,
		readProviderHistory: async () => null,
		send: noop,
		resendFailedTurn: noop,
		sendUnconfirmedAgain: noop,
		answerCloudQuestion: noop,
		retryTurn: noop,
		editRetryableTurn: async () => undefined,
		answerPending: noop,
		interrupt: noop,
		resumeProvider: noop,
		dismissActionError: () => {},
		loadMoreQueued: noop,
		dequeueMessage: async () => "",
	};
}
