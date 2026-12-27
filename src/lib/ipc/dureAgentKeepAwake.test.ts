import { expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { createAgentKeepAwakeClient } from "./dureAgentKeepAwake";

const authority = testDureBackendRouteAuthority("team", "process-1", "team");
const answer = (result: Record<string, unknown>) => ({
	schemaVersion: 1,
	backendId: "team",
	backendGeneration: "process-1",
	routeAuthority: authority,
	result: { schemaVersion: 1, ...result },
});

it("reads and sets one agent's choice, and takes no answer about another", async () => {
	const invoke = vi.fn().mockResolvedValue(answer({ agentId: "a", keepAwake: true }));
	const client = createAgentKeepAwakeClient("team", invoke);
	expect(await client.get("a")).toEqual({ keepAwake: true, routeAuthority: authority });
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({ operation: "agent_runtime.keep_awake.get", body: { schemaVersion: 1, agentId: "a" } });
	await client.set("a", true, authority);
	expect(invoke.mock.calls[1]?.[1]).toMatchObject({
		operation: "agent_runtime.keep_awake.set",
		body: { schemaVersion: 1, agentId: "a", keepAwake: true },
	});
	await expect(client.get("b")).rejects.toMatchObject({ code: "agent_runtime_transition_response_invalid" });
	invoke.mockResolvedValue(answer({ agentId: "a" }));
	await expect(client.get("a")).rejects.toMatchObject({ code: "agent_runtime_transition_response_invalid" });
});
