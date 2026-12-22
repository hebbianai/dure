import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StoreApi } from "zustand";
import { DEFAULT_NOTIFY_PREFS, type NotifyPrefs } from "@/lib/settings/notifyPrefs";

interface AppFacts {
	agents: { id: string }[];
	notifyPrefs: Partial<NotifyPrefs>;
}

const mocks = vi.hoisted(() => ({
	store: undefined as unknown as StoreApi<AppFacts>,
}));

// The person's conversations with their agents: the count follows them,
// since an exit counts while the person's message waits for its agent.
const direct = vi.hoisted(() => ({ listeners: new Set<() => void>() }));
vi.mock("@/lib/team/direct/appDirectConversations", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/team/direct/appDirectConversations")>()),
	directConversations: () => ({
		getState: () => ({ rows: [], unread: 0, asking: 0, sources: [], more: false }),
		subscribe: (listener: () => void) => {
			direct.listeners.add(listener);
			return () => direct.listeners.delete(listener);
		},
	}),
}));

vi.mock("@/store", async () => {
	const { create: createStore } = await import("zustand");
	mocks.store = createStore<AppFacts>(() => ({ agents: [], notifyPrefs: {} }));
	return { useStore: mocks.store };
});

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { followWaitingCount, waitingCount } from "@/lib/agents/waitingCount";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";

beforeEach(() => {
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useTeamUnread.setState(useTeamUnread.getInitialState(), true);
	mocks.store.setState({
		agents: ["a", "b"].map((id) => ({ id })),
		notifyPrefs: { ...DEFAULT_NOTIFY_PREFS },
	});
});

describe("waitingCount", () => {
	it("adds the agents a person is needed for to the unread channels and agents, an agent of both once", () => {
		useAgentAttention.setState({ displayStates: { a: "blocked", b: "input" } });
		useTeamUnread.setState({ channels: 3, agents: 1, unreadFrom: ["a"] });
		expect(waitingCount()).toBe(5);
	});

	it("includes server agents' unread messages without double counting agents that also need a person (#2997)", () => {
		useAgentAttention.setState({ displayStates: { a: "blocked", b: "input" } });
		useTeamUnread.setState({
			channels: 1,
			agents: 2,
			unreadFrom: ["a"],
			serverAgents: 3,
			serverUnreadFrom: ["b"],
		});
		// Both a (local) and b (server) have unread words, so neither is counted again in needsYou.
		expect(waitingCount()).toBe(6);
		useTeamUnread.setState({ serverAgents: 0, serverUnreadFrom: [] });
		expect(waitingCount()).toBe(4);
	});

	it("is the same number with the Dock badge switched off", () => {
		useAgentAttention.setState({ displayStates: { a: "blocked" } });
		mocks.store.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS, appIconBadge: false } });
		expect(waitingCount()).toBe(1);
	});
});

describe("followWaitingCount", () => {
	it("tells of each fact the number reads until stopped, and not of the badge's switch", () => {
		const changed = vi.fn();
		const stop = followWaitingCount(changed);
		useAgentAttention.setState({ displayStates: { a: "blocked" } });
		useTeamUnread.setState({ channels: 1 });
		useTeamUnread.setState({ serverAgents: 2, serverUnreadFrom: ["b"] });
		mocks.store.setState({ agents: [{ id: "a" }] });
		for (const listener of direct.listeners) listener();
		expect(changed).toHaveBeenCalledTimes(5);
		mocks.store.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS, appIconBadge: false } });
		expect(changed).toHaveBeenCalledTimes(5);
		stop();
		useTeamUnread.setState({ channels: 2 });
		expect(changed).toHaveBeenCalledTimes(5);
		expect(direct.listeners.size).toBe(0);
	});
});
