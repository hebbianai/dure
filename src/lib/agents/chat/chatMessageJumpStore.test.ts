import { afterEach, describe, expect, it } from "vitest";
import { useChatMessageJumpStore } from "@/lib/agents/chat/chatMessageJumpStore";

afterEach(() => {
	useChatMessageJumpStore.setState({ jump: null, returnBanner: null });
});

describe("chatMessageJumpStore", () => {
	it("issues unique jump tokens and clears stale jumps and banners on account switch", () => {
		const store = useChatMessageJumpStore.getState();
		const first = store.requestJump({
			backendProfileId: "local",
			agentId: "agent-1",
			interactionSessionId: "session-1",
			timelineEpoch: "timeline-1",
			sequence: 4,
			itemId: "msg-4",
			query: "ECONNREFUSED",
			accountScopeKey: "scope-a",
		});
		const second = store.requestJump({
			backendProfileId: "local",
			agentId: "agent-1",
			interactionSessionId: "session-1",
			timelineEpoch: "timeline-1",
			sequence: 4,
			itemId: "msg-4",
			query: "ECONNREFUSED",
			accountScopeKey: "scope-a",
		});
		expect(second.id).toBeGreaterThan(first.id);
		expect(useChatMessageJumpStore.getState().returnBanner?.query).toBe(
			"ECONNREFUSED",
		);

		useChatMessageJumpStore.getState().reconcileAccountScope("scope-b");
		expect(useChatMessageJumpStore.getState().jump).toBeNull();
		expect(useChatMessageJumpStore.getState().returnBanner).toBeNull();
	});
});
