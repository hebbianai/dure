import { beforeEach, describe, expect, it } from "vitest";
import { chosenAgentTitle } from "@/lib/workspace/pane/paneTitle";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";
import {
	recordContinuation,
	useContinuedConversations,
} from "./continuedConversations";
import {
	continuingAgents,
	conversationNameMove,
	sharedConversations,
	withConversationNameMoved,
	withViewCarried,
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
	/** One step of the main window's service: who ended, who goes on. */
	const move = (
		agents: readonly Agent[],
		ended: string[],
		continuing: string,
		awaited: string[] = [],
	): readonly Agent[] => {
		const endedIds = new Set(ended);
		const { continued } = useContinuedConversations.getState();
		const name = conversationNameMove(agents, endedIds, continuing, continued);
		recordContinuation(
			endedIds,
			continuing,
			new Set(agents.map(({ id }) => id)),
			(id) => awaited.includes(id),
			name,
		);
		return name ? withConversationNameMoved(agents, name) : agents;
	};
	const renamed = (agents: readonly Agent[], id: string, displayName?: string) =>
		agents.map((agent) => (agent.id === id ? { ...agent, displayName } : agent));
	const without = (agents: readonly Agent[], id: string) =>
		agents.filter((agent) => agent.id !== id);
	beforeEach(() => useContinuedConversations.setState({ continued: {} }));

	it("keeps the name a person gave, whatever --name a script passed", () => {
		const moved = move([lead, resumed], ["lead"], "claude-1");
		expect(titles(moved)).toEqual(["ai quant lead (1)", "ai quant lead"]);
		// The registry name, worktree and session stay each Agent's own.
		expect(moved.map(({ name }) => name)).toEqual(["lead", "claude-1"]);
	});

	it("keeps a title Dure suggested apart from one a person gave, on the Agent it moves to", () => {
		const suggested = onSession("first", { displayName: "Fix the login", suggestedName: "Fix the login" });
		const [, next] = move([suggested, resumed], ["first"], "claude-1");
		expect([next.displayName, next.suggestedName]).toEqual(["Fix the login", "Fix the login"]);
		useContinuedConversations.setState({ continued: {} });
		const renamed = { ...suggested, displayName: "Login" };
		const [, given] = move([renamed, resumed], ["first"], "claude-1");
		expect([given.displayName, given.suggestedName]).toEqual(["Login", undefined]);
	});

	it("moves a name once: what a person calls the Agent afterwards stays", () => {
		const moved = move([lead, resumed], ["lead"], "claude-1");
		expect(move(moved, ["lead"], "claude-1")).toBe(moved);
		// They cleared the name to get the automatic title back.
		const cleared = renamed(moved, "claude-1");
		expect(move(cleared, ["lead"], "claude-1")).toBe(cleared);
	});

	it("tells two Agents apart that were started under one --name, before the backend says it was given", () => {
		const first = onSession("first", { name: "lead-auth", nameSupplied: true });
		const second = onSession("second", { name: "lead-auth" });
		const moved = move([first, second], ["first"], "second");
		expect(titles(moved)).toEqual(["lead-auth (1)", "lead-auth"]);
	});

	it("follows the conversation through more than one Agent", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		const both = [...once, onSession("claude-2")];
		expect(titles(move(both, ["lead", "claude-1"], "claude-2"))).toEqual([
			"ai quant lead (1)",
			"ai quant lead (2)",
			"ai quant lead",
		]);
	});

	it("gives the name back when the first Agent goes on again", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		expect(titles(move(once, ["claude-1"], "lead"))).toEqual([
			"ai quant lead",
			"ai quant lead (1)",
		]);
	});

	it("gives it back by a record of the first version, which names no title", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		useContinuedConversations.setState({
			continued: { lead: { nextAgentId: "claude-1" } },
		});
		expect(titles(move(once, ["claude-1"], "lead"))).toEqual([
			"ai quant lead",
			"ai quant lead (1)",
		]);
	});

	it("gives back the name a person gave meanwhile", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		const boss = renamed(once, "claude-1", "boss");
		expect(titles(move(boss, ["claude-1"], "lead"))).toEqual(["boss", "boss (1)"]);
	});

	it("keeps a person's own name on an Agent they go back to", () => {
		const once = move([lead, resumed], ["lead"], "claude-1");
		const agents = renamed(once, "lead", "first attempt");
		expect(move(agents, ["claude-1"], "lead")).toBe(agents);
	});

	it("leaves an earlier Agent out while the next one's end is not observed yet", () => {
		const run = (id: string) =>
			onSession(id, { name: "lead-auth", nameSupplied: true });
		const once = move([run("a"), run("b")], ["a"], "b");
		const chain = move([...once, run("c")], ["a", "b"], "c");
		expect(titles(chain)).toEqual(["lead-auth (1)", "lead-auth (2)", "lead-auth"]);
		// After a relaunch the ends arrive one by one.
		expect(move(chain, ["a"], "c")).toBe(chain);
		expect(move(chain, ["a", "b"], "c")).toBe(chain);
	});

	describe("when the Agent it went on in was removed", () => {
		const went = () => move([lead, resumed], ["lead"], "claude-1");

		it("finds the name with the one before it", () => {
			const agents = [...without(went(), "claude-1"), onSession("c")];
			expect(titles(move(agents, ["lead"], "c"))).toEqual([
				"ai quant lead (1)",
				"ai quant lead",
			]);
		});

		it("does not take what a person calls that record since for it", () => {
			const agents = [
				...without(renamed(went(), "lead", "first attempt"), "claude-1"),
				onSession("c"),
			];
			expect(move(agents, ["lead"], "c")).toBe(agents);
		});

		it("leaves the Agent alone that had gone on from it already", () => {
			const chain = move(
				[...went(), onSession("c")],
				["lead", "claude-1"],
				"c",
			);
			// A person cleared the name, then removed the one in between.
			const agents = without(renamed(chain, "c"), "claude-1");
			expect(move(agents, ["lead"], "c")).toBe(agents);
			expect(move(agents, ["lead"], "c")).toBe(agents);
		});

		it("keeps a person's own number in a name that never moved", () => {
			const release = { ...lead, displayName: "release (2)" };
			const own = { ...resumed, displayName: "hotfix" };
			const agents = move([release, own], ["lead"], "claude-1");
			expect(
				titles(
					move([...without(agents, "claude-1"), onSession("c")], ["lead"], "c"),
				),
			).toEqual(["release (2) (1)", "release (2)"]);
		});
	});

	it("moves a name that its backend reported after the continuation was recorded", () => {
		const run = onSession("lead", { name: "lead-auth" });
		const before = move([run, resumed], ["lead"], "claude-1", ["lead"]);
		const known = before.map((agent) =>
			agent.id === "lead" ? { ...agent, nameSupplied: true } : agent,
		);
		const moved = move(known, ["lead"], "claude-1");
		expect(titles(moved)).toEqual(["lead-auth (1)", "lead-auth"]);
		expect(move(moved, ["lead"], "claude-1")).toBe(moved);
	});

	it("leaves the live Agent's name alone when a person renames the ended record", () => {
		const agents = [
			onSession("lead", { name: "lead-auth" }),
			{ ...resumed, displayName: "lead2" },
		];
		move(agents, ["lead"], "claude-1", ["lead"]);
		const old = renamed(agents, "lead", "old try");
		expect(move(old, ["lead"], "claude-1")).toBe(old);
	});

	it("carries the view it was shown in, and keeps a person's own choice", () => {
		const read = { ...lead, nativeView: "conversation" as const };
		const view = (next: Agent) =>
			withViewCarried([read, next], new Set(["lead"]), "claude-1", {})[1]
				?.nativeView;
		expect(view(resumed)).toBe("conversation");
		expect(view({ ...resumed, nativeView: "terminal" })).toBe("terminal");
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
