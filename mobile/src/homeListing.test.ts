import { describe, expect, it, vi } from "vitest";
import { agentWay } from "./homeListing";
import type { HomeRow } from "./homeProjection";

/** An agent as home lists it. */
const listed = (name: string, ready = true, displayState = "working") =>
	({
		agentId: `agent-${name}`,
		provider: "claude",
		projectName: "dure",
		displayState,
		row: {
			source: {
				kind: "hub",
				hubId: "hub-1",
				reachable: true,
				session: { session_id: name, ready, provider_id: "claude", lifecycle: "running" },
			},
		},
	}) as unknown as HomeRow;

describe("the way from a conversation to its agent", () => {
	it("is found only where the agent's session opens", () => {
		const open = vi.fn();
		const way = agentWay([listed("login")], "agent-login", open);
		expect(way.project).toBe("dure");
		way.open?.();
		expect(open).toHaveBeenCalledTimes(1);
		expect(agentWay([listed("login", false, "exited")], "agent-login", open).open).toBeUndefined();
		expect(agentWay([], "agent-login", open)).toEqual({});
	});

	it("tells whether the agent works now, as its row's mark says", () => {
		expect(agentWay([listed("login")], "agent-login", vi.fn()).works).toBe(true);
		expect(agentWay([listed("login", true, "waiting")], "agent-login", vi.fn()).works).toBeUndefined();
		expect(agentWay([listed("login", false, "exited")], "agent-login", vi.fn()).works).toBeUndefined();
	});
});
