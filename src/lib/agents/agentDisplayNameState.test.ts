import { beforeEach, describe, expect, it } from "vitest";
import {
	renameAgentDisplayName,
	suggestAgentDisplayName,
} from "@/lib/agents/agentDisplayNameState";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const agent: Agent = {
	id: "agent-1",
	name: "codex-1",
	provider: "codex",
	projectId: "project-1",
	worktreePath: "/repo/.worktrees/codex-1",
	branch: "agent/codex-1",
	sessionId: "session-1",
	sessionKind: "pty",
};

describe("renameAgentDisplayName", () => {
	beforeEach(() => useStore.setState({ agents: [agent] }));

	it("changes only presentation metadata", () => {
		renameAgentDisplayName(agent.id, "Release QA");

		expect(useStore.getState().agents[0]).toEqual({
			...agent,
			displayName: "Release QA",
		});
	});

	it("clears the override without changing resource coordinates", () => {
		useStore.setState({ agents: [{ ...agent, displayName: "Release QA" }] });
		renameAgentDisplayName(agent.id, " ");

		expect(useStore.getState().agents[0]).toEqual({
			...agent,
			displayName: undefined,
		});
	});

	it("records the title Dure suggested, and never puts it over a name a person gave", () => {
		const named = () => {
			const { displayName, suggestedName } = useStore.getState().agents[0];
			return [displayName, suggestedName];
		};
		suggestAgentDisplayName(agent.id, agent.name);
		expect(named()).toEqual([undefined, undefined]);
		suggestAgentDisplayName(agent.id, "Fix the login");
		expect(named()).toEqual(["Fix the login", "Fix the login"]);
		renameAgentDisplayName(agent.id, "Login");
		expect(named()).toEqual(["Login", undefined]);
		// The person's own words, also when they are the same ones.
		renameAgentDisplayName(agent.id, "Fix the login");
		expect(named()).toEqual(["Fix the login", undefined]);

		// Named before the suggestion came.
		useStore.setState({ agents: [{ ...agent, displayName: "Login" }] });
		suggestAgentDisplayName(agent.id, "Fix the login");
		expect(named()).toEqual(["Login", undefined]);
	});
});
