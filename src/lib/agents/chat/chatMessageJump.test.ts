import { describe, expect, it } from "vitest";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import { agentChatTimelineItems } from "@/lib/agents/chat/agentChatTimelineItems";
import type { AgentTimelineSettledPageV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	askedChatMessagePlace,
	chatTimelineItemKeyForMessage,
} from "@/lib/agents/chat/chatMessageJump";

function samplePage(
	sequences: number[],
	hasMore = false,
): AgentTimelineSettledPageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "session-1",
			agentId: "agent-1",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "gen-1", providerEpoch: "epoch-1" },
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: !hasMore,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows: sequences.map((seq) => ({
			cursor: { epoch: "timeline-1", sequence: seq },
			item: {
				itemId: `msg-${seq}`,
				turnId: `turn-${Math.ceil(seq / 2)}`,
				clientMessageId: `turn-${Math.ceil(seq / 2)}`,
				providerMessageId: null,
				body: {
					type: "message",
					role: seq % 2 === 1 ? "user" : "assistant",
					markdown: `Message ${seq}`,
				},
				createdAtMs: seq * 1_000,
			},
		})),
		pendingRequests: [],
		activeTurn: null,
		latestFailure: null,
		recovery: null,
		goal: null,
		finalCursor: {
			epoch: "timeline-1",
			sequence: sequences[sequences.length - 1] ?? 0,
		},
		hasMore,
	};
}

describe("chatMessageJump", () => {
	it("classifies unread, here, earlier, and gone targets accurately", () => {
		const target = {
			timelineEpoch: "timeline-1",
			sequence: 3,
			itemId: "msg-3",
		};
		expect(askedChatMessagePlace(undefined, target)).toBe("unread");
		expect(askedChatMessagePlace(samplePage([1, 2, 3, 4], false), target)).toBe(
			"here",
		);
		expect(askedChatMessagePlace(samplePage([10, 11, 12], true), target)).toBe(
			"earlier",
		);
		expect(askedChatMessagePlace(samplePage([10, 11, 12], false), target)).toBe(
			"gone",
		);
		expect(
			askedChatMessagePlace(samplePage([10, 11, 12], true), {
				...target,
				timelineEpoch: "older-epoch",
			}),
		).toBe("gone");
	});

	it("resolves the exact timeline item key for a message row", () => {
		const page = samplePage([1, 2, 3, 4]);
		const items = agentChatTimelineItems(projectAgentChatTranscript(page.rows));
		const key = chatTimelineItemKeyForMessage(items, {
			timelineEpoch: "timeline-1",
			sequence: 2,
			itemId: "msg-2",
		});
		expect(key).toBeTruthy();
		expect(key?.startsWith("history:")).toBe(true);
	});
});
