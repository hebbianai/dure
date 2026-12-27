import { afterEach, describe, expect, it } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { readWorkConversationList, readWorkRowName } from "@/lib/work/workRows";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const started = (agentId: string): StartedNewAgent => ({
	requestId: `start-${agentId}`,
	agentId,
	name: agentId,
	profile: "local",
	conversation: `dm-${agentId}`,
	seq: 1,
	place: "org-1",
});

const agent = (id: string, startedAtMs: number) =>
	agentFixture({ id, name: id, sessionId: `session-${id}`, startedAtMs });

const direct = (agentId: string, name?: string): DirectConversation => ({
	conversation: `dm-${agentId}`,
	kind: "dm",
	with: [
		{ principal: "p-person", kind: "person" },
		{ principal: `p-${agentId}`, kind: "agent", agentId, ...(name ? { name } : {}) },
	],
	newest: { seq: 1, atMs: 1, author: `p-${agentId}`, text: "", files: 0 },
	unread: 0,
	lastReadSeq: 1,
	key: `local dm-${agentId}`,
	source: { profile: "local" },
	notSent: false,
});

describe("readWorkConversationList", () => {
	const initialAgents = useStore.getState().agents;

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

	it("keeps an agent that its backend put to rest where an idle one is, and leaves an ended one out (#3928)", () => {
		useStore.setState({ agents: [agent("resting", 1_000), agent("ended", 2_000)] });
		useAgentAttention.setState({ displayStates: { resting: "exited", ended: "exited" }, restingSince: { resting: 5 } });
		const { rows } = readWorkConversationList([]);
		expect(rows.map((row) => [row.agent?.id, row.agent?.session])).toEqual([["resting", "live"]]);
	});

	it("calls a row by the app's title for its agent, else by its conversation's name for it", () => {
		const titled = agent("titled", 1_000);
		useStore.setState({ agents: [titled] });
		const { rows } = readWorkConversationList([direct("titled", "reviewer"), direct("other", "helper")]);
		const row = (agentId: string) => rows.find((each) => each.key === `local\n${agentId}`);
		expect(readWorkRowName(row("titled")!)).toBe(agentTitle(titled, useStore.getState()));
		expect(readWorkRowName(row("titled")!)).not.toBe("reviewer");
		expect(readWorkRowName(row("other")!)).toBe("helper");
	});
});
