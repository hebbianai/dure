import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StoreApi } from "zustand";
import { DEFAULT_NOTIFY_PREFS, type NotifyPrefs } from "@/lib/settings/notifyPrefs";

interface AppFacts {
	agents: { id: string }[];
	notifyPrefs: Partial<NotifyPrefs>;
	/** What Work's list reads besides, where a test reads its rows. */
	sessionActivity?: Record<string, never>;
	pinnedPanes?: Record<string, never>;
}

const mocks = vi.hoisted(() => ({
	store: undefined as unknown as StoreApi<AppFacts>,
}));

// The person's conversations with their agents: the count follows them,
// since an exit counts while the person's message waits for its agent.
const direct = vi.hoisted(() => ({
	listeners: new Set<() => void>(),
	rows: [] as unknown[],
	/** The entries the list reads. */
	sources: [] as { profile: string }[],
	/** The workspace each entry reaches: two entries to one server reach one. */
	workspaces: new Map<string, { organization: string }>(),
}));
vi.mock("@/lib/team/direct/appDirectConversations", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/team/direct/appDirectConversations")>()),
	directConversations: () => ({
		getState: () => ({ rows: direct.rows, unread: 0, asking: 0, sources: direct.sources, more: false }),
		workspaceOf: (profile: string) => direct.workspaces.get(profile),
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

import { waitingReview } from "@/test/waitingReviewFixture";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { followWaitingCount, waitingCount } from "@/lib/agents/waitingCount";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { changeRow, noChoices, rowChoices } from "@/lib/work/workSections";

beforeEach(() => {
	direct.rows = [];
	direct.sources = [];
	direct.workspaces.clear();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
	mocks.store.setState({
		agents: ["a", "b"].map((id) => ({ id })),
		notifyPrefs: { ...DEFAULT_NOTIFY_PREFS },
	});
});

describe("waitingCount", () => {
	it("updates when just a project reader's question changes", () => {
		const changed = vi.fn();
		const stop = followWaitingCount(changed);
		try {
			useAgentAttention.setState({ waitingReviews: [{ ...waitingReview, authorId: "a" }] });
			expect(changed).toHaveBeenCalled();
			expect(waitingCount()).toBe(1);
			useAgentAttention.setState({ waitingReviews: [] });
			expect(waitingCount()).toBe(0);
		} finally {
			stop();
		}
	});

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

	it("counts an agent of whom nobody knows whether it has the person's message, once (#4301)", () => {
		const lost = (agentId: string, over: object = {}) => ({
			key: `local\n${agentId}`,
			source: { profile: "local" },
			conversation: `cnv-${agentId}`,
			kind: "dm",
			with: [{ principal: `prn-${agentId}`, kind: "agent", agentId, name: agentId }],
			newest: { seq: 2, atMs: 1, author: "prn-reader", text: "Run lint.", files: 0 },
			unread: 0,
			asking: 0,
			lastReadSeq: 2,
			messagesUnconfirmed: true,
			...over,
		});
		// The app runs "a"; "server" is an agent only its conversation names.
		direct.rows = [lost("a"), lost("server")];
		expect(waitingCount()).toBe(2);
		// A stopped agent takes nothing until someone resumes it: its row says so
		// and the number leaves it out. Resumed, it counts like the others.
		useAgentAttention.setState({ displayStates: { a: "exited" } });
		expect(waitingCount()).toBe(1);
		useAgentAttention.setState({ displayStates: { a: "waiting" } });
		expect(waitingCount()).toBe(2);
		// One that needs the person too, or whose words wait unread, counts once.
		useAgentAttention.setState({ displayStates: { a: "blocked" } });
		expect(waitingCount()).toBe(2);
		direct.rows = [lost("a"), lost("server", { unread: 1 })];
		useTeamUnread.setState({ channels: 0, agents: 1, unreadFrom: ["server"] });
		expect(waitingCount()).toBe(2);
		// The same conversation through a second entry to this computer, with both
		// entries in the list, an agent that was removed and a message the agent
		// has add nothing.
		useAgentAttention.setState({ displayStates: {} });
		useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
		direct.sources = [{ profile: "local" }, { profile: "other" }];
		for (const entry of ["local", "other"]) direct.workspaces.set(entry, { organization: "org-here" });
		const removed = [{ principal: "prn-gone", kind: "agent", agentId: "gone", name: "gone", here: false }];
		direct.rows = [
			lost("a"),
			lost("a", { key: "other\na", source: { profile: "other" } }),
			lost("gone", { with: removed }),
			lost("b", { messagesUnconfirmed: undefined, messagesReceived: true }),
		];
		expect(waitingCount()).toBe(1);
		// The list pairs the stopped agent with its conversation through its own
		// entry alone. Through the second one nobody knows that it stopped: that
		// row waits as before, and the number counts it.
		useAgentAttention.setState({ displayStates: { a: "exited" } });
		expect(waitingCount()).toBe(1);
		direct.rows = [lost("a")];
		expect(waitingCount()).toBe(0);
		direct.rows = [lost("a"), lost("a", { key: "other\na", source: { profile: "other" } })];
		useAgentAttention.setState({ displayStates: {} });
		// Words of the agent's that the number doesn't count, in a muted conversation
		// or a list that is behind, leave it counted once: its row waits on top.
		direct.rows = [lost("a", { unread: 1 }), lost("a", { key: "other\na", source: { profile: "other" }, unread: 1 })];
		expect(waitingCount()).toBe(1);
		direct.sources = [];
		direct.workspaces.clear();
		// Two servers' agents of one id, which the app doesn't list, are two rows
		// in the list and count twice; one conversation through two entries to a
		// server counts once.
		const on = (server: string, over: object = {}) => lost("x", { key: `${server}\nx`, source: { profile: server }, ...over });
		direct.rows = [on("s1"), on("s2")];
		expect(waitingCount()).toBe(2);
		for (const server of ["s1", "s2"]) direct.workspaces.set(server, { organization: "org-server" });
		direct.rows = [on("s1"), on("s2")];
		expect(waitingCount()).toBe(1);
		// A server's conversation whose words wait unread counts as unread alone.
		direct.workspaces.clear();
		direct.rows = [on("s1", { unread: 1 })];
		expect(waitingCount()).toBe(1);
		direct.rows = [];
		expect(waitingCount()).toBe(0);
	});

	it("brings a row that was hidden while its agent was stopped back on Resume, and counts it (#4301)", ({ onTestFinished }) => {
		onTestFinished(() => {
			useWorkListChoices.setState(noChoices);
		});
		mocks.store.setState({ sessionActivity: {}, pinnedPanes: {} });
		direct.rows = [
			{
				key: "local\na",
				source: { profile: "local" },
				conversation: "cnv-a",
				kind: "dm",
				with: [{ principal: "prn-a", kind: "agent", agentId: "a", name: "a" }],
				newest: { seq: 2, atMs: 1, author: "prn-reader", text: "Run lint.", files: 0 },
				unread: 0,
				asking: 0,
				lastReadSeq: 2,
				messagesUnconfirmed: true,
			},
		];
		const row = () => {
			const found = readWorkConversationList().rows.find((each) => each.key === "local\na");
			if (!found) throw new Error("the conversation has no row");
			return found;
		};
		// Stopped, its row calls nobody and can be hidden.
		useAgentAttention.setState({ displayStates: { a: "exited" } });
		useWorkListChoices.setState(changeRow(noChoices, row(), { operation: "hide" }));
		expect(rowChoices(row(), useWorkListChoices.getState())).toMatchObject({ hidden: true });
		expect(waitingCount()).toBe(0);
		// Resumed with the message still unconfirmed, the row is back, on top and
		// counted: a counted row can't stay hidden.
		useAgentAttention.setState({ displayStates: { a: "waiting" } });
		expect(row().waits).toBe(true);
		expect(rowChoices(row(), useWorkListChoices.getState())).toMatchObject({ hidden: false, canHide: false });
		expect(waitingCount()).toBe(1);
		// Once the agent has it, the row is hidden again as the person left it.
		direct.rows = [{ ...(direct.rows[0] as object), messagesUnconfirmed: undefined, messagesReceived: true }];
		expect(rowChoices(row(), useWorkListChoices.getState())).toMatchObject({ hidden: true });
		expect(waitingCount()).toBe(0);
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

	it("tells when an agent that isn't running turns out to be at rest, or nobody knows any more whether it ended", () => {
		const changed = vi.fn();
		const stop = followWaitingCount(changed);
		useAgentAttention.setState({ restingSince: { a: 1 } });
		expect(changed).toHaveBeenCalledTimes(1);
		useAgentAttention.setState({ recoveryUnknown: { a: true } });
		expect(changed).toHaveBeenCalledTimes(2);
		stop();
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
