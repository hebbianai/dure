import { describe, expect, it, vi } from "vitest";
import {
	parseAgentConversationSearchResultV1,
	searchDureAgentConversations,
} from "@/lib/ipc/dureAgentConversationSearch";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

function envelope(profileId: string, result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: `backend-${profileId}`,
		backendGeneration: "gen-1",
		routeAuthority: testDureBackendRouteAuthority(
			`backend-${profileId}`,
			"gen-1",
			profileId,
		),
		result,
	};
}

describe("dureAgentConversationSearch", () => {
	it("parses a valid search response and sends exact targets", async () => {
		const invokeCommand = vi.fn(async () =>
			envelope("local", {
				schemaVersion: 1,
				hits: [
					{
						interactionSessionId: "session-1",
						agentId: "agent-1",
						providerId: "claude",
						timelineEpoch: "timeline-1",
						sequence: 14,
						itemId: "msg-14",
						role: "assistant",
						excerpt: "Investigated ECONNREFUSED on port 5432.",
						exactPhrase: true,
						createdAtMs: 1_700_000_000_000,
					},
				],
				truncated: false,
				incompleteSessionIds: [],
				unsearchedSessionIds: [],
			}),
		);

		const outcome = await searchDureAgentConversations(
			"local",
			{
				query: "ECONNREFUSED",
				targets: [{ interactionSessionId: "session-1", agentId: "agent-1" }],
				limit: 25,
			},
			invokeCommand,
		);

		expect(outcome.kind).toBe("ok");
		if (outcome.kind === "ok") {
			expect(outcome.result.hits).toHaveLength(1);
			expect(outcome.result.hits[0]?.sequence).toBe(14);
			expect(outcome.result.hits[0]?.role).toBe("assistant");
		}
		expect(invokeCommand).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "agent_conversation.search",
				body: {
					schemaVersion: 1,
					query: "ECONNREFUSED",
					targets: [{ interactionSessionId: "session-1", agentId: "agent-1" }],
					limit: 25,
				},
			}),
		);
	});

	it("returns unsupported when the backend lacks the search capability", async () => {
		const invokeCommand = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing capability",
				details: { capability: "agent_conversation.search.v1" },
			};
		});

		const outcome = await searchDureAgentConversations(
			"ssh-old",
			{
				query: "timeout",
				targets: [{ interactionSessionId: "session-1", agentId: "agent-1" }],
			},
			invokeCommand,
		);
		expect(outcome).toEqual({ kind: "unsupported" });
	});

	it("returns unreachable when transport fails", async () => {
		const invokeCommand = vi.fn(async () => {
			throw new Error("ssh dial failed");
		});

		const outcome = await searchDureAgentConversations(
			"ssh-down",
			{
				query: "timeout",
				targets: [{ interactionSessionId: "session-1", agentId: "agent-1" }],
			},
			invokeCommand,
		);
		expect(outcome.kind).toBe("unreachable");
	});

	it("rejects malformed search responses", () => {
		expect(
			parseAgentConversationSearchResultV1({
				schemaVersion: 1,
				hits: [{ interactionSessionId: "s", sequence: 0 }],
				truncated: false,
				incompleteSessionIds: [],
				unsearchedSessionIds: [],
			}),
		).toBeUndefined();
	});
});
