import { expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { readAgentRuntimeHold } from "./dureAgentRuntimeHold";

const answer = (result: Record<string, unknown>) => ({
	schemaVersion: 1,
	backendId: "team",
	backendGeneration: "process-1",
	routeAuthority: testDureBackendRouteAuthority("team", "process-1", "team"),
	result: { schemaVersion: 1, ...result },
});

it("reads what holds an agent's waiting change, or that nothing does", async () => {
	const invoke = vi.fn().mockResolvedValueOnce(answer({ reasonCode: "agent_input_pending" })).mockResolvedValueOnce(answer({}));
	expect(await readAgentRuntimeHold("team", "a", invoke)).toBe("agent_input_pending");
	expect(invoke.mock.calls[0]?.[1]).toMatchObject({ operation: "agent_runtime.at_rest.inspect", body: { schemaVersion: 1, agentId: "a" } });
	expect(await readAgentRuntimeHold("team", "a", invoke)).toBeUndefined();
});
