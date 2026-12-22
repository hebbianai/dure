// @vitest-environment jsdom

import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

// The person's conversations as the direct list read them, none unless a
// test gives some, and the needs-person authority's map.
const listed = vi.hoisted(() => ({
	rows: [] as DirectConversation[],
	sources: [{ profile: "local", state: "ready" }],
	needs: new Map() as NeedsPersonMap,
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => {
	const state = () => ({ rows: listed.rows, sources: listed.sources });
	return {
		useDirectConversations: state,
		directConversations: () => ({
			getState: state,
			subscribe: () => () => undefined,
			workspaceOf: () => undefined,
		}),
	};
});
vi.mock("@/lib/agents/needsPersonFacts", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/needsPersonFacts")>()),
	readNeedsPerson: () => listed.needs,
}));

import { useWorkConversations, workRowKeyOf } from "@/components/work/useWorkConversations";

const initial = useStore.getState();
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useAgentAttention.setState({ displayStates: {} });
	listed.rows = [];
	listed.needs = new Map();
});

// One agent id on this computer and on a server, each with its own session.
// Neither has words, a recorded start or a lead, so their latest activity
// alone orders them.
const here = agentFixture({ id: "agent-twin", sessionId: "session-here" });
const there = agentFixture({
	id: "agent-twin",
	sessionId: "session-there",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "server",
		interactionSessionId: "interaction-there",
	},
});

/** The list's rows when each session was last active at these times. */
function rowsWhen(hereAt: number, thereAt: number): string[] {
	useAgentAttention.setState({ displayStates: { "agent-twin": "working" } });
	useStore.setState({
		agents: [here, there],
		sessionActivity: {
			"session-here": { text: "here", at: hereAt },
			"session-there": { text: "there", at: thereAt },
		},
	});
	const { result, unmount } = renderHook(() => useWorkConversations());
	const keys = result.current.rows.map((row) => row.key);
	unmount();
	return keys;
}

describe("the Work list's order by activity (#3259)", () => {
	it("reads each backend's agent by its own sessions, though two have one id", () => {
		expect(workRowKeyOf(here)).not.toBe(workRowKeyOf(there));
		expect(rowsWhen(1_000, 2_000)).toEqual([workRowKeyOf(there), workRowKeyOf(here)]);
		expect(rowsWhen(2_000, 1_000)).toEqual([workRowKeyOf(here), workRowKeyOf(there)]);
	});
});

describe("an agent whose provider exited on its own (#3407)", () => {
	/** The person's conversation with `agentId`, its newest words by `author`. */
	const talk = (agentId: string, author: string): DirectConversation => ({
		conversation: `dm-${agentId}`,
		kind: "dm",
		with: [{ principal: `p-${agentId}`, kind: "agent", agentId }],
		newest: { seq: 2, atMs: 1_000, author, text: "", files: 0 },
		unread: 0,
		lastReadSeq: 2,
		key: `local dm-${agentId}`,
		source: { profile: "local" },
		notSent: false,
	});

	it("waits for the person only while the person's message is its newest", () => {
		useStore.setState({
			agents: ["asked", "answered"].map((id) => agentFixture({ id, sessionId: `session-${id}` })),
		});
		useAgentAttention.setState({ displayStates: { asked: "exited", answered: "exited" } });
		listed.needs = new Map([
			["asked", { reason: "unexpected_exit" as const }],
			["answered", { reason: "unexpected_exit" as const }],
		]);
		listed.rows = [talk("asked", "p-person"), talk("answered", "p-answered")];
		const { result } = renderHook(() => useWorkConversations());
		expect(result.current.rows.map((row) => [row.agent?.id, row.waits])).toEqual([
			["asked", true],
			["answered", false],
		]);
	});
});
