import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";

export const catalogSource = {
	key: "fixture-catalog",
	load: async () => ({ models: codexModelCatalog }),
};

const noop = () => {};
const ready = async () => {};
const noLiveText: ReturnType<AgentChatSessionView["liveText"]["read"]> = [];
export const chatSession: AgentChatSessionView = {
	draftIdentity: {
		agentId: "chat-fixture",
		backendProfileId: "local",
		interactionSessionId: "chat-session",
	},
	phase: "ready",
	reconnecting: false,
	sending: false,
	savingGoal: false,
	putGoal: async () => true,
	retryTurnAvailable: false,
	interrupting: false,
	loadingOlder: false,
	queuedMessages: [],
	page: {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "chat-session",
			agentId: "chat-fixture",
			providerId: "codex",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "fixture", providerEpoch: "fixture" },
			timelineEpoch: "fixture",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		goal: null,
		latestFailure: null,
		finalCursor: { epoch: "fixture", sequence: 0 },
		hasMore: false,
	},
	liveText: { subscribe: () => noop, read: () => noLiveText },
	retryConnection: noop,
	loadOlder: ready,
	readProviderHistory: async () => null,
	send: ready,
	resendFailedTurn: ready,
	sendUnconfirmedAgain: ready,
	answerCloudQuestion: ready,
	loadMoreQueued: ready,
	retryTurn: ready,
	editRetryableTurn: ready,
	answerPending: ready,
	interrupt: ready,
	resumeProvider: ready,
	dismissActionError: noop,
	dequeueMessage: async () => "",
};
