import { describe, expect, it } from "vitest";
import { chosenAgentTitle } from "@/lib/workspace/pane/paneTitle";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";
import {
	continuingAgents,
	sharedConversations,
	withConversationNameMoved,
} from "./conversationContinuation";

const onSession = (id: string, patch: Partial<Agent> = {}) =>
	managedAgentFixture({
		id,
		name: id,
		provider: "claude",
		conversationId: "conversation-1",
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `session-${id}` }),
		...patch,
	});
const lead = onSession("lead", {
	displayName: "ai quant lead",
	credentialId: "account-a",
});
const resumed = onSession("claude-1", {
	nameSupplied: true,
	credentialId: "account-b",
});
const observed = (agents: Agent[], activity: Record<string, string>) =>
	({
		agents,
		agentActivity: activity,
		sessionAgentRuntimeState: {},
	}) as Parameters<typeof continuingAgents>[0];

describe("continuingAgents", () => {
	it("finds the Agent that goes on with the conversation on another account", () => {
		const state = observed([lead, resumed], {
			lead: "exited",
			"claude-1": "waiting",
		});
		expect(continuingAgents(state, "lead")).toEqual([resumed]);
	});

	it("finds nobody for an Agent whose own session has not ended", () => {
		for (const activity of ["waiting", "connecting"]) {
			const state = observed([lead, resumed], {
				lead: activity,
				"claude-1": "waiting",
			});
			expect(continuingAgents(state, "lead")).toEqual([]);
		}
	});

	it.each([
		["another backend", { runtimeBinding: managedBindingFixture({ sessionId: "s", backendProfileId: "other" }) }],
		["another provider", { provider: "codex" as const }],
		["another conversation", { conversationId: "conversation-2" }],
	])("finds nobody on %s", (_name, patch) => {
		const other = onSession("other", patch);
		const state = observed([lead, other], { lead: "exited", other: "waiting" });
		expect(continuingAgents(state, "lead")).toEqual([]);
	});

	it("lists every candidate when more than one runs it", () => {
		const second = onSession("claude-2");
		const state = observed([lead, resumed, second], {
			lead: "exited",
			"claude-1": "waiting",
			"claude-2": "working",
		});
		expect(continuingAgents(state, "lead")).toEqual([resumed, second]);
	});
});

describe("sharedConversations", () => {
	it("leaves out conversations only one Agent records", () => {
		const alone = onSession("alone", { conversationId: "conversation-2" });
		const unknown = onSession("unknown", { conversationId: undefined });
		expect(sharedConversations([lead, alone, resumed, unknown])).toEqual([
			[lead, resumed],
		]);
	});
});

describe("withConversationNameMoved", () => {
	const titles = (agents: readonly Agent[]) => agents.map(chosenAgentTitle);

	it("keeps the name a person gave, whatever --name a script passed", () => {
		const moved = withConversationNameMoved(
			[lead, resumed],
			new Set(["lead"]),
			"claude-1",
		);
		expect(titles(moved)).toEqual(["ai quant lead (1)", "ai quant lead"]);
		// The registry name, worktree and session stay each Agent's own.
		expect(moved.map(({ name }) => name)).toEqual(["lead", "claude-1"]);
	});

	it("moves nothing a second time, also after a restart", () => {
		const moved = withConversationNameMoved(
			[lead, resumed],
			new Set(["lead"]),
			"claude-1",
		);
		expect(
			withConversationNameMoved(moved, new Set(["lead"]), "claude-1"),
		).toBe(moved);
	});

	it("tells two Agents apart that were started under one --name", () => {
		const first = onSession("first", { name: "lead-auth", nameSupplied: true });
		const second = onSession("second", { name: "lead-auth", nameSupplied: true });
		const moved = withConversationNameMoved(
			[first, second],
			new Set(["first"]),
			"second",
		);
		expect(titles(moved)).toEqual(["lead-auth (1)", "lead-auth"]);
		expect(
			withConversationNameMoved(moved, new Set(["first"]), "second"),
		).toBe(moved);
	});

	it("follows the conversation through more than one Agent", () => {
		const once = withConversationNameMoved(
			[lead, resumed],
			new Set(["lead"]),
			"claude-1",
		);
		const twice = withConversationNameMoved(
			[...once, onSession("claude-2")],
			new Set(["lead", "claude-1"]),
			"claude-2",
		);
		expect(titles(twice)).toEqual([
			"ai quant lead (1)",
			"ai quant lead (2)",
			"ai quant lead",
		]);
	});

	it("keeps a name the continuing Agent was given since", () => {
		const agents = [lead, { ...resumed, displayName: "quant, take two" }];
		expect(
			withConversationNameMoved(agents, new Set(["lead"]), "claude-1"),
		).toBe(agents);
	});

	it("has nothing to move when nobody named the ended Agent", () => {
		const agents = [onSession("claude-resume-1a2b"), resumed];
		expect(
			withConversationNameMoved(
				agents,
				new Set(["claude-resume-1a2b"]),
				"claude-1",
			),
		).toBe(agents);
	});
});
