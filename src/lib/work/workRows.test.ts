import { afterEach, describe, expect, it } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentKey, type WorkConversationRow } from "@/lib/work/conversationList";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	readWorkConversationList,
	startedRowKey,
	type WorkListAgent,
	workListAgents,
	workRowName,
} from "@/lib/work/workRows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const app = (id: string, more: Partial<Agent> = {}) => ({ id, ...more }) as Agent;

const started = (agentId: string): StartedNewAgent => ({
	requestId: `start-${agentId}`,
	agentId,
	name: agentId,
	profile: "local",
	conversation: `dm-${agentId}`,
	seq: 1,
	place: "org-1",
});

describe("workListAgents", () => {
	it("reads each agent's place in the list from the relations, the needs-person map and its state", () => {
		const agents = [app("lead"), app("worker"), app("gone"), app("new")];
		const listed = workListAgents(agents, {
			relations: {
				managerOf: (id) => (id === "worker" ? "lead" : undefined),
				managedBy: (id) => (id === "lead" ? ["worker"] : []),
			},
			needsPerson: new Set(["worker"]),
			displayStates: { lead: "working", worker: "input", gone: "exited", new: "unknown" },
			activityTimes: new Map([["lead", 50]]),
		});
		expect(listed.map(({ app: _app, ...rest }) => rest)).toEqual([
			{ id: "lead", profile: "local", managed: false, leads: true, needsPerson: false, session: "live", activityAt: 50 },
			{ id: "worker", profile: "local", managed: true, leads: false, needsPerson: true, session: "live" },
			{ id: "gone", profile: "local", managed: false, leads: false, needsPerson: false, session: "ended" },
			// Not reached yet is not ended.
			{ id: "new", profile: "local", managed: false, leads: false, needsPerson: false, session: "unreached" },
		]);
		expect(listed[0].app).toBe(agents[0]);
	});

	it("carries when an agent was made, which places a new one in the list, and nothing where that wasn't kept", () => {
		const listed = workListAgents([app("new", { startedAtMs: 1_000 }), app("old")], {
			relations: { managerOf: () => undefined, managedBy: () => [] },
			needsPerson: new Set(),
			displayStates: {},
			activityTimes: new Map(),
		});
		expect(listed[0].startedAt).toBe(1_000);
		expect(listed[1]).not.toHaveProperty("startedAt");
	});
});

describe("startedRowKey", () => {
	it("is the key of the row of the agent New started, and none before New started one", () => {
		expect(startedRowKey(started("a1"))).toBe(agentKey("local", "a1"));
		expect(startedRowKey(null)).toBeUndefined();
		expect(startedRowKey(undefined)).toBeUndefined();
	});
});

describe("readWorkConversationList", () => {
	const initialAgents = useStore.getState().agents;
	const agent = (id: string, startedAtMs: number): Agent => ({
		id,
		name: id,
		provider: "claude",
		projectId: "project-1",
		worktreePath: `/repo/.worktrees/${id}`,
		branch: `agent/${id}`,
		sessionId: `session-${id}`,
		sessionKind: "pty",
		startedAtMs,
	});

	afterEach(() => {
		useWorkNewStore.setState(useWorkNewStore.getInitialState(), true);
		useAgentAttention.setState(useAgentAttention.getInitialState(), true);
		useStore.setState({ agents: initialAgents });
	});

	it("lists the agent New has just started first, as Work does", () => {
		useStore.setState({ agents: [agent("first", 1_000), agent("newest", 3_000), agent("middle", 2_000)] });
		useAgentAttention.setState({ displayStates: { first: "working", newest: "working", middle: "working" } });
		const ids = () => readWorkConversationList([]).rows.map((row) => row.agent?.id);
		// The newest made first while nothing was started from New.
		expect(ids()).toEqual(["newest", "middle", "first"]);
		useWorkNewStore.getState().setStarted(started("first"));
		expect(ids()).toEqual(["first", "newest", "middle"]);
	});
});

describe("workRowName", () => {
	const row = (party: { name?: string; agentId?: string }): WorkConversationRow<WorkListAgent> => ({
		key: "k",
		waits: false,
		direct: {
			conversation: "dm",
			kind: "dm",
			with: [
				{ principal: "p-person", kind: "person" },
				{ principal: "p-agent", kind: "agent", ...party },
			],
			newest: { seq: 1, atMs: 1, author: "p-agent", text: "", files: 0 },
			unread: 0,
			lastReadSeq: 1,
			key: "local dm",
			source: { profile: "local" },
			notSent: false,
		},
	});

	it("calls a row by the app's title for its agent, else by its conversation's name for it", () => {
		expect(workRowName(row({ name: "reviewer", agentId: "a1" }), "Review the menu")).toBe("Review the menu");
		expect(workRowName(row({ name: "reviewer", agentId: "a1" }), undefined)).toBe("reviewer");
		expect(workRowName(row({ agentId: "a1" }), undefined)).toBe("a1");
		expect(workRowName(undefined, undefined)).toBe("");
	});
});
