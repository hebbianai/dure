import { describe, expect, it } from "vitest";
import {
	type AgentManagerLinkV1,
	withoutAgentManagerChoices,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

describe("withReportedAgentManagerLinks", () => {
	const session = { sessionId: "s-1", workspaceId: "ws" };
	const agent = (id: string, extra: Partial<Agent> = {}) =>
		({ ...managedAgentFixture({ id }), ...extra }) as Agent;

	it("rewrites only the Agents whose reported facts change", () => {
		const unchanged = agent("work-1", {
			runParent: { ...session, leadAgentId: "lead" },
			managerChoice: { topLevel: true },
		});
		const missing = agent("work-2");
		const unreported = agent("work-3", { managerChoice: { agentId: "lead" } });
		const agents = [unchanged, missing, unreported];
		const reported = new Map<string, AgentManagerLinkV1>([
			[
				"work-1",
				{
					runParent: { ...session, leadAgentId: "lead" },
					managerChoice: { topLevel: true },
				},
			],
			["work-2", { runParent: session, managerChoice: { agentId: "work-1" } }],
			["work-3", { runParent: session }],
		]);
		const next = withReportedAgentManagerLinks(agents, reported);
		expect(next[0]).toBe(unchanged);
		expect(next[1]).toEqual({
			...missing,
			runParent: session,
			managerChoice: { agentId: "work-1" },
		});
		// A fact the backend did not report stays.
		expect(next[2]).toEqual({ ...unreported, runParent: session });
		expect(withReportedAgentManagerLinks(next, reported)).toBe(next);
		expect(withReportedAgentManagerLinks(agents, new Map())).toBe(agents);
	});

	it("drops only the named choices", () => {
		const chosen = agent("work-1", { managerChoice: { topLevel: true } });
		const other = agent("work-2", { managerChoice: { agentId: "work-1" } });
		const agents = [chosen, other];
		const next = withoutAgentManagerChoices(agents, new Set(["work-1"]));
		expect(next[0]).not.toHaveProperty("managerChoice");
		expect(next[1]).toBe(other);
		expect(withoutAgentManagerChoices(next, new Set(["work-1"]))).toBe(next);
	});
});
