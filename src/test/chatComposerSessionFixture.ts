import { vi } from "vitest";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	claudeModelCatalog,
	codexModelCatalog,
} from "@/test/providerModelCatalogFixtures";
import { heldLiveText } from "@/test/chatLiveTextFixture";

export function chatComposerSessionFixture(
	providerId: string,
): AgentChatSessionView {
	return {
		draftIdentity: {
			agentId: "agent-1",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		phase: "ready",
		reconnecting: false,
		sending: false,
		savingGoal: false,
		putGoal: vi.fn(async () => true),
		retryTurnAvailable: false,
		interrupting: false,
		loadingOlder: false,
		queuedMessages: [],
		page: {
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				agentId: "agent-1",
				providerId,
				executionProfile: { kind: "provider_default" },
				providerConversationRef: null,
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
			rows: [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "catalog",
						turnId: null,
						clientMessageId: null,
						providerMessageId: null,
						createdAtMs: 1,
						body: {
							type: "provider_evidence",
							namespace: `provider.${providerId}`,
							kind: "provider_catalog",
							value: {
								models:
									providerId === "codex"
										? codexModelCatalog
										: claudeModelCatalog,
							},
						},
					},
				},
			],
			pendingRequests: [],
			activeTurn: null,
			recovery: null,
			latestFailure: null,
			goal: null,
			finalCursor: { epoch: "timeline-1", sequence: 1 },
			hasMore: false,
		},
		liveText: heldLiveText(),
		retryConnection: vi.fn(),
		loadOlder: vi.fn(async () => {}),
		readProviderHistory: vi.fn(async () => null),
		send: vi.fn(async () => {}),
		resendFailedTurn: vi.fn(async () => {}),
		sendUnconfirmedAgain: vi.fn(async () => {}),
		answerCloudQuestion: vi.fn(async () => {}),
		retryTurn: vi.fn(async () => {}),
		editRetryableTurn: vi.fn(async () => undefined),
		answerPending: vi.fn(async () => {}),
		interrupt: vi.fn(async () => {}),
		resumeProvider: vi.fn(async () => {}),
		dismissActionError: vi.fn(),
		loadMoreQueued: vi.fn(async () => {}),
		dequeueMessage: vi.fn(async () => ""),
	};
}
