// @vitest-environment jsdom

import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

// No backend to read: the rows are the app's agents alone.
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	useDirectConversations: () => ({ rows: [], sources: [] }),
	directConversations: () => ({ workspaceOf: () => undefined }),
}));

import { useWorkConversations, workRowKeyOf } from "@/components/work/useWorkConversations";

const initial = useStore.getState();
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useAgentAttention.setState({ displayStates: {} });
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
