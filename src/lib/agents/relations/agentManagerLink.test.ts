import { describe, expect, it } from "vitest";
import {
	type AgentManagerLinkV1,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
import { runReportsToOf } from "@/lib/agents/relations/agentRelationFacts";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

describe("withReportedAgentManagerLinks", () => {
	const session = { sessionId: "s-1", workspaceId: "ws" };
	const agent = (id: string, extra: Partial<Agent> = {}) =>
		({ ...managedAgentFixture({ id }), ...extra }) as Agent;

	it("gives the current lead time to answer and clears the override on return", () => {
		const worker = agent("worker", {runParent:{agentId:"first"},managerChoice:{agentId:"listed"}});
		expect(runReportsToOf([worker])(worker)).toBe("first");
		const [moved] = withReportedAgentManagerLinks([worker],new Map([["worker",{noticeParentId:"second"}]]));
		expect(runReportsToOf([moved])(moved)).toBe("second");
		const [back] = withReportedAgentManagerLinks([moved],new Map([["worker",{leadNotTold:false}]]));
		expect(runReportsToOf([back])(back)).toBe("first");
	});

	it("rewrites only the Agents whose reported facts change", () => {
		const unchanged = agent("work-1", {
			runParent: { ...session, leadAgentId: "lead" },
			managerChoice: { topLevel: true },
		});
		const missing = agent("work-2");
		const unreported = agent("work-3", { managerChoice: { agentId: "lead" } });
		const gone = agent("work-4", { managerChoice: { agentId: "lead" } });
		const agents = [unchanged, missing, unreported, gone];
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
			["work-4", { managerChoice: null }],
		]);
		const next = withReportedAgentManagerLinks(agents, reported);
		expect(next[0]).toBe(unchanged);
		expect(next[1]).toEqual({
			...missing,
			runParent: session,
			managerChoice: { agentId: "work-1" },
		});
		// A choice the backend said nothing of stays, and one it has not goes.
		expect(next[2]).toEqual({ ...unreported, runParent: session });
		expect(next[3]).not.toHaveProperty("managerChoice");
		// So does whether its lead is told of it.
		const notTold = new Map([["work-2", { leadNotTold: true }]]);
		const [, untold] = withReportedAgentManagerLinks(next, notTold);
		expect(untold).toEqual({ ...next[1], leadNotTold: true });
		expect(withReportedAgentManagerLinks([untold], notTold)[0]).toBe(untold);
		expect(withReportedAgentManagerLinks([untold], reported)[0]).toBe(untold);
		const [told] = withReportedAgentManagerLinks([untold], new Map([["work-2", { leadNotTold: false }]]));
		expect(told).toEqual(next[1]);
		expect(withReportedAgentManagerLinks(next, reported)).toBe(next);
		expect(withReportedAgentManagerLinks(agents, new Map())).toBe(agents);
	});
});
