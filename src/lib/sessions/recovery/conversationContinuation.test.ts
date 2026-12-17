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

	it("takes an Agent the app launched itself for its own backend's", () => {
		const byRun = onSession("by-run", {
			runtimeBinding: managedBindingFixture({
				sessionId: "session-by-run",
				backendProfileId: "local",
			}),
		});
		const state = observed([lead, byRun], { lead: "exited", "by-run": "waiting" });
		expect(continuingAgents(state, "lead")).toEqual([byRun]);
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
	const move = (
		agents: readonly Agent[],
		ended: string[],
		continuing: string,
		acted: Record<string, string> = {},
		awaited: string[] = [],
	) =>
		withConversationNameMoved(
			agents,
			new Set(ended),
			continuing,
			Object.fromEntries(
				Object.entries(acted).map(([id, nextAgentId]) => [
					id,
					{
						nextAgentId,
						...(awaited.includes(id) ? { nameAwaited: true as const } : {}),
					},
				]),
			),
		);

	it("keeps the name a person gave, whatever --name a script passed", () => {
		const moved = move([lead, resumed], ["lead"], "claude-1");
		expect(titles(moved)).toEqual(["ai quant lead (1)", "ai quant lead"]);
		// The registry name, worktree and session stay each Agent's own.
		expect(moved.map(({ name }) => name)).toEqual(["lead", "claude-1"]);
	});

	it("moves a name once: what a person calls the Agent afterwards stays", () => {
		const moved = move([lead, resumed], ["lead"], "claude-1");
		const acted = { lead: "claude-1" };
		expect(move(moved, ["lead"], "claude-1", acted)).toBe(moved);
		// They cleared the name to get the automatic title back.
		const cleared = moved.map((agent) =>
			agent.id === "claude-1" ? { ...agent, displayName: undefined } : agent,
		);
		expect(move(cleared, ["lead"], "claude-1", acted)).toBe(cleared);
	});

	it("tells two Agents apart that were started under one --name, before the backend says it was given", () => {
		const first = onSession("first", { name: "lead-auth", nameSupplied: true });
		const second = onSession("second", { name: "lead-auth" });
		const moved = move([first, second], ["first"], "second");
		expect(titles(moved)).toEqual(["lead-auth (1)", "lead-auth"]);
	});

	it("follows the conversation through more than one Agent", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		const twice = move(
			[...once, onSession("claude-2")],
			["lead", "claude-1"],
			"claude-2",
			{ lead: "claude-1" },
		);
		expect(titles(twice)).toEqual([
			"ai quant lead (1)",
			"ai quant lead (2)",
			"ai quant lead",
		]);
	});

	it("gives the name back when the first Agent goes on again", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		const back = move(once, ["claude-1"], "lead", { lead: "claude-1" });
		expect(titles(back)).toEqual(["ai quant lead", "ai quant lead (1)"]);
	});

	it("keeps a person's own name on an Agent they go back to", () => {
		const agents = [
			{ ...lead, displayName: "first attempt" },
			{ ...resumed, displayName: "ai quant lead" },
		];
		expect(move(agents, ["claude-1"], "lead", { lead: "claude-1" })).toBe(agents);
	});

	it("leaves an earlier Agent out while the next one's end is not observed yet", () => {
		// After a relaunch the ends arrive one by one.
		const chain = [
			onSession("a", { name: "lead-auth", displayName: "lead-auth (1)" }),
			onSession("b", { name: "lead-auth", displayName: "lead-auth (2)" }),
			onSession("c", { name: "lead-auth", nameSupplied: true }),
		];
		const acted = { a: "b", b: "c" };
		expect(move(chain, ["a"], "c", acted)).toBe(chain);
		expect(move(chain, ["a", "b"], "c", acted)).toBe(chain);
	});

	it("finds the name with the Agent before one that was removed", () => {
		const left = { ...lead, displayName: "ai quant lead (1)" };
		expect(
			titles(move([left, onSession("c")], ["lead"], "c", { lead: "gone" })),
		).toEqual(["ai quant lead (1)", "ai quant lead"]);
	});

	it("moves a name that its backend reported after the continuation was recorded", () => {
		const run = onSession("lead", { name: "lead-auth", nameSupplied: true });
		const acted = { lead: "claude-1" };
		const moved = move([run, resumed], ["lead"], "claude-1", acted, ["lead"]);
		expect(titles(moved)).toEqual(["lead-auth (1)", "lead-auth"]);
		// Once: what the record is left with, or renamed to, is not awaited.
		expect(move(moved, ["lead"], "claude-1", acted, ["lead"])).toBe(moved);
	});

	it("leaves the live Agent's name alone when a person renames the ended record", () => {
		const agents = [
			onSession("lead", { name: "lead-auth", displayName: "old try" }),
			{ ...resumed, displayName: "lead2" },
		];
		expect(
			move(agents, ["lead"], "claude-1", { lead: "claude-1" }, ["lead"]),
		).toBe(agents);
	});

	it("numbers the ended one when a person gave both the same name", () => {
		const agents = [lead, { ...resumed, displayName: "ai quant lead" }];
		expect(titles(move(agents, ["lead"], "claude-1"))).toEqual([
			"ai quant lead (1)",
			"ai quant lead",
		]);
	});

	it("keeps a name the continuing Agent was given since", () => {
		const agents = [lead, { ...resumed, displayName: "quant, take two" }];
		expect(move(agents, ["lead"], "claude-1")).toBe(agents);
	});

	it("takes a person's own number for part of the name", () => {
		const numbered = { ...lead, displayName: "release (2)" };
		expect(titles(move([numbered, resumed], ["lead"], "claude-1"))).toEqual([
			"release (2) (1)",
			"release (2)",
		]);
	});

	it("keeps a long name's number, which tells the two apart", () => {
		const long = { ...lead, displayName: "q".repeat(120) };
		const [ended, continuing] = titles(
			move([long, resumed], ["lead"], "claude-1"),
		);
		expect(continuing).toBe("q".repeat(120));
		expect(ended).toBe(`${"q".repeat(116)} (1)`);
	});

	it("has nothing to move when nobody named the ended Agent", () => {
		const agents = [onSession("claude-resume-1a2b"), resumed];
		expect(move(agents, ["claude-resume-1a2b"], "claude-1")).toBe(agents);
	});
});
