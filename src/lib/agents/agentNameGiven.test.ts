import { describe, expect, it } from "vitest";
import { agentNameGiven } from "@/lib/agents/agentNameGiven";
import type { ContinuedConversationsByEndedAgent } from "@/lib/sessions/recovery/continuedConversations";
import type { Agent } from "@/types";

const agent = (patch: Partial<Agent> = {}) => ({ id: "agent-1", name: "claude-1", ...patch }) as Agent;

const given = (
	one: Agent,
	continued: ContinuedConversationsByEndedAgent = {},
	others: Agent[] = [],
) => agentNameGiven(one, [one, ...others], continued);

describe("agentNameGiven", () => {
	it("is a name stored for the agent, also from before Dure recorded who wrote it", () => {
		expect(given(agent({ displayName: "Release QA" }))).toBe(true);
		// A number at the end is a person's own, where Dure left no record.
		expect(given(agent({ displayName: "Release (2)" }))).toBe(true);
	});

	it("is no title Dure or the agent's program made up", () => {
		// What its program reports, or the name it was started with.
		expect(given(agent())).toBe(false);
		expect(given(agent({ displayName: "claude-1" }))).toBe(false);
		expect(given(agent({ name: "lead-auth", nameSupplied: true }))).toBe(false);
		expect(given(agent({ displayName: "Fix the login", suggestedName: "Fix the login" }))).toBe(false);
		expect(given(agent({ displayName: "Login", suggestedName: "Fix the login" }))).toBe(true);
	});

	it("is not the name an ended record is left with, until a person calls it something else", () => {
		const left = { "agent-1": { nextAgentId: "agent-2", passedOn: { title: "Release QA", leftAs: "Release QA (1)" } } };
		expect(given(agent({ displayName: "Release QA (1)" }), left)).toBe(false);
		expect(given(agent({ displayName: "First try" }), left)).toBe(true);
		// The first version did not write what it left: the name that went on
		// tells.
		const first = { "agent-1": { nextAgentId: "agent-2" } };
		const next = agent({ id: "agent-2", name: "claude-2", displayName: "Release QA" });
		expect(given(agent({ displayName: "Release QA (1)" }), first, [next])).toBe(false);
		expect(given(agent({ displayName: "Something (1)" }), first, [next])).toBe(true);
		expect(given(next, first, [agent({ displayName: "Release QA (1)" })])).toBe(true);
	});
});
