import { expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { readRestingAgents } from "./dureAgentResting";

const answer = (result: Record<string, unknown>) => ({
	schemaVersion: 1,
	backendId: "team",
	backendGeneration: "process-1",
	routeAuthority: testDureBackendRouteAuthority("team", "process-1", "team"),
	result: { schemaVersion: 1, ...result },
});

it("reads since when each agent rests, and leaves out an entry it can't read and one a schedule started", async () => {
	const invoke = vi.fn().mockResolvedValue(
		answer({
			agents: [
				{ agentId: "a", restingSinceMs: 7, name: "worker" },
				{ agentId: "failed", restingSinceMs: 8, lastTurnFailed: { reason: "provider_error" } },
				{ agentId: "limited", restingSinceMs: 10, lastTurnFailed: { reason: "usage_limit" } },
				{ agentId: "throttled", restingSinceMs: 11, lastTurnFailed: { reason: "rate_limit" } },
				{ agentId: "unsaid", restingSinceMs: 9, lastTurnFailed: {} },
				{ agentId: "b", restingSinceMs: "7" },
				{ agentId: "c", restingSinceMs: 7, startedBySchedule: true },
				null,
			],
		}),
	);
	expect(await readRestingAgents("team", invoke)).toEqual({
		since: { a: 7, failed: 8, unsaid: 9, limited: 10, throttled: 11 },
		afterFailure: { failed: true, unsaid: true, limited: "limit", throttled: "limit" },
	});
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({
		operation: "agent_runtime.resting.list",
		body: { schemaVersion: 1 },
	});
});

it("knows no resting agent of a backend that predates the list, and fails on any other error", async () => {
	const refused = (code: string, details = {}) => vi.fn().mockRejectedValue({ code, message: "refused", retryable: false, details });
	const missing = refused("backend_transport_capability_missing", { capability: "agent_runtime.resting.list.v1" });
	expect(await readRestingAgents("team", missing)).toBeUndefined();
	await expect(readRestingAgents("team", refused("agent_runtime_store_failed"))).rejects.toMatchObject({
		code: "agent_runtime_store_failed",
	});
});
