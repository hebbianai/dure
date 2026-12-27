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
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { noChoices } from "@/lib/work/workSections";

beforeEach(() => {
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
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

	it("counts a schedule whose run waits for an answer, until its agent is listed (#3460)", () => {
		const waiting = new Map([["run", { scheduleId: "nightly", name: "Nightly", provider: "codex", sinceMs: 1 }]]);
		useFailedStarts.getState().questionsChanged(waiting);
		expect(waitingCount()).toBe(1);
		mocks.store.setState({ agents: [{ id: "run" }] });
		expect(waitingCount()).toBe(0);
		useFailedStarts.getState().questionsChanged(new Map());
	});

	it("is the same number with the Dock badge switched off", () => {
		useAgentAttention.setState({ displayStates: { a: "blocked" } });
		mocks.store.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS, appIconBadge: false } });
		expect(waitingCount()).toBe(1);
	});
});

describe("followWaitingCount", () => {
	it("follows hide and restore until stopped, leaving folds and sections alone", ({ onTestFinished }) => {
		const changed = vi.fn();
		const stop = followWaitingCount(changed);
		onTestFinished(() => {
			stop();
			useWorkListChoices.setState(noChoices);
		});
		useWorkListChoices.setState({ folded: { other: "1" }, sections: { row: "Later" } });
		expect(changed).not.toHaveBeenCalled();
		useWorkListChoices.setState({ hidden: { row: "no-message" } });
		expect(changed).toHaveBeenCalledTimes(1);
		useWorkListChoices.setState({ hidden: {} });
		expect(changed).toHaveBeenCalledTimes(2);
		stop();
		useWorkListChoices.setState(noChoices);
		expect(changed).toHaveBeenCalledTimes(2);
	});

	it("tells of each fact the number reads until stopped, and not of the badge's switch", () => {
		const changed = vi.fn();
		const stop = followWaitingCount(changed);
		useAgentAttention.setState({ displayStates: { a: "blocked" } });
		useTeamUnread.setState({ channels: 1 });
		mocks.store.setState({ agents: [{ id: "a" }] });
		for (const listener of direct.listeners) listener();
		expect(changed).toHaveBeenCalledTimes(4);
		useFailedStarts.getState().keep("local\na", undefined, { agentId: "a", name: "a" });
		expect(changed).toHaveBeenCalledTimes(5);
		// Read again, it waits as before.
		useFailedStarts.getState().keep("local\na", undefined, { agentId: "a", name: "a" });
		expect(changed).toHaveBeenCalledTimes(5);
		useFailedStarts.getState().keep("local\na", undefined);
		expect(changed).toHaveBeenCalledTimes(6);
		mocks.store.setState({ notifyPrefs: { ...DEFAULT_NOTIFY_PREFS, appIconBadge: false } });
		expect(changed).toHaveBeenCalledTimes(6);
		const waiting = () => new Map([["run", { scheduleId: "nightly", name: "Nightly", provider: "codex", sinceMs: 1 }]]);
		useFailedStarts.getState().questionsChanged(waiting());
		expect(changed).toHaveBeenCalledTimes(7);
		// Read again, it waits as before.
		useFailedStarts.getState().questionsChanged(waiting());
		expect(changed).toHaveBeenCalledTimes(7);
		useFailedStarts.getState().questionsChanged(new Map());
		expect(changed).toHaveBeenCalledTimes(8);
		stop();
		useTeamUnread.setState({ channels: 2 });
		expect(changed).toHaveBeenCalledTimes(8);
		expect(direct.listeners.size).toBe(0);
	});
});
