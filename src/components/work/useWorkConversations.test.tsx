// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { useHubSidebarLayoutForSpaces } from "@/components/hub/useHubSidebarLayout";
import type { SidebarLayout } from "@/lib/hub/sidebarLayout";
import * as layout from "@/lib/hub/sidebarLayout";
import { WorkFinishedBand } from "@/components/work/WorkFinishedBand";
import { useWorkListProjection } from "@/components/work/useWorkListProjection";
import { t } from "@/lib/i18n";
import * as actions from "@/lib/work/workListActions";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import * as conversations from "@/lib/ipc/conversations";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";

// The person's conversations as the direct list read them, none unless a
// test gives some, and the needs-person authority's map.
const listed = vi.hoisted(() => ({
	tail: vi.fn(),
	rows: [] as DirectConversation[],
	sources: [{ profile: "local", state: "ready" }],
	needs: new Map() as NeedsPersonMap,
}));
vi.mock("@/lib/agents/chat/agentChatSessionRuntime", async (original) => ({
	...(await original<typeof import("@/lib/agents/chat/agentChatSessionRuntime")>()),
	readAgentChatTail: listed.tail,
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
import { turnWasStopped } from "@/lib/work/workTurnReads";

const initial = useStore.getState();
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	listed.rows = [];
	listed.needs = new Map();
	listed.tail.mockReset();
	vi.useRealTimers();
	vi.restoreAllMocks();
	useWorkConversationStore.setState(useWorkConversationStore.getInitialState(), true);
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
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

function useList() {
	const list = useWorkConversations();
	return { ...useWorkListProjection(list), selected: list.selected };
}

function List({ counts, remove }: { counts: number[]; remove: () => Promise<void> }) {
	const { projected, stillFinished, nameOf } = useList();
	counts.push(projected.finished.length);
	return projected.finished.length ? <WorkFinishedBand rows={projected.finished} stillFinished={stillFinished}
		rowNameOf={nameOf} renderRow={() => null} removeAgent={remove} /> : null;
}

describe("Work conversations with an agent", () => {
	function phone() {
		const send = vi.fn<(layout: SidebarLayout) => void>();
		const spaces: never[] = [];
		const hook = renderHook(() => useHubSidebarLayoutForSpaces(send, spaces));
		const placements = () => send.mock.calls[send.mock.calls.length - 1][0].placements;
		const time = (id: string) => Object.values(placements())
			.find((seat) => seat.presentation?.agentId === id)?.presentation?.settledAtMs;
		const stopped = (id: string) => Object.values(placements())
			.find((seat) => seat.presentation?.agentId === id)?.presentation?.stoppedAtMs;
		return { send, time, stopped, placements, ...hook };
	}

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

	function chats(prefix: string, count = 1, ended = false) {
		const agents = Array.from({ length: count }, (_, index) => {
			const id = count === 1 ? prefix : `${prefix}-${index}`;
			return agentFixture({ id, sessionId: id, interactionProfile: {
				schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: id,
			} });
		});
		const local = Object.fromEntries(agents.map(({ id }) => [id, {
			agentId: id, interactionSessionId: id, timelineEpoch: id, turnCompletedSequence: "1",
			activity: "waiting", lifecycle: ended ? "exited" : "running", attention: "none",
		} as const]));
		listed.rows = agents.map(({ id }) => talk(id, `p-${id}`));
		useStore.setState({ agents, structuredAgentRuntimeTiers: { local } });
		useAgentAttention.setState({ displayStates: Object.fromEntries(agents.map(({ id }) => [id, ended ? "exited" : "waiting"])) });
		listed.tail.mockImplementation(async ({ interactionSessionId }) => answer(interactionSessionId));
		return local;
	}

	function answer(id: string, state = "turn_completed", detail: string | null = null) {
		return {
			binding: { agentId: id, interactionSessionId: id, timelineEpoch: id, providerId: "codex" },
			rows: [{ item: { body: { type: "lifecycle", state, detail } } }],
			pendingRequests: [], activeTurn: null, latestFailure: state === "turn_failed" ? { reason: "unknown" } : null,
		};
	}

	function terminal(id: string) {
		const identity = {
			...stopFenceFixture({ terminalEpoch: id }), sessionId: id, workspaceId: "workspace-1",
			schemaVersion: 1 as const, revision: "1", observedThroughOutputSeq: "1", source: "provider_event" as const,
			providerId: "codex" as const, conversationId: id,
		};
		const agent = managedAgentFixture({ id, sessionId: id, runtimeBinding: managedBindingFixture({ conversationIdentity: identity }) });
		const host = { ...identity, lifecycle: "running", activity: "waiting", attention: "none", turnCompletedCount: "1" } as const;
		return { agent, host };
	}

	it.each(["Chat", "cloud"])("keeps a %s confirmation through rest with Work closed until a new turn", async (kind) => {
		const id = `rest-${kind}`;
		const local = chats(id);
		if (kind === "cloud") listed.tail.mockResolvedValue({ ...answer(id), place: { kind: "cloud" } });
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		work.unmount();
		expect(hub.time(id)).toBe(1_000);
		const rest = (turnCompletedSequence: string) => act(() => {
			useAgentAttention.setState({ displayStates: { [id]: "exited" }, restingSince: { [id]: Date.now() } });
			useStore.setState({ structuredAgentRuntimeTiers: { local: {
				[id]: { ...local[id], lifecycle: "exited", turnCompletedSequence },
			} } });
		});
		rest("1");
		expect(hub.time(id)).toBe(1_000);
		rest("2");
		expect(hub.time(id)).toBeUndefined();
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it("keeps the terminal's confirmation when the Host goes away at rest until the next completed turn", async () => {
		const id = "rest-native";
		const { agent, host } = terminal(id);
		const transcript = vi.spyOn(conversations, "readProviderConversationTranscript").mockResolvedValue({
			schemaVersion: 1, provider: "codex", conversationId: id, historyComplete: true,
			entries: [{ role: "agent", text: "Done" }], finalResponse: "Done",
		});
		listed.rows = [talk(id, `p-${id}`)];
		useStore.setState({ agents: [agent], sessionAgentRuntimeState: { [id]: host } });
		useAgentAttention.setState({ displayStates: { [id]: "waiting" }, turns: { [id]: { terminalEpoch: id, completed: 1 } } });
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		work.unmount();
		expect(hub.time(id)).toBe(1_000);
		act(() => {
			useStore.setState({ sessionAgentRuntimeState: {} });
			useAgentAttention.setState({ displayStates: { [id]: "exited" }, restingSince: { [id]: Date.now() } });
		});
		expect(hub.time(id)).toBe(1_000);
		act(() => useAgentAttention.setState({ turns: { [id]: { terminalEpoch: id, completed: 2 } } }));
		expect(hub.time(id)).toBeUndefined();
		expect(transcript).toHaveBeenCalledTimes(1);
	});

	it("withdraws a prior confirmation on a failed rest even with Work closed", async () => {
		const id = "failed-rest";
		chats(id);
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		work.unmount();
		expect(hub.time(id)).toBe(1_000);
		act(() => useAgentAttention.setState({
			displayStates: { [id]: "exited" }, restingSince: { [id]: 5 }, restingAfterFailure: { [id]: true },
		}));
		expect(Object.values(hub.placements())[0].presentation).toMatchObject({ displayState: "error", restingSinceMs: 5 });
		expect(hub.time(id)).toBeUndefined();
	});

	const DAY = 86_400_000;
	/** Puts these agents to rest `ago` before now, without a conversation. */
	function rest(ids: readonly string[], ago: number) {
		listed.rows = [];
		useAgentAttention.setState({
			displayStates: Object.fromEntries(ids.map((id) => [id, "exited"])),
			restingSince: Object.fromEntries(ids.map((id) => [id, Date.now() - ago])),
		});
	}

	it("folds an agent nobody wrote to a day after it came to rest, and returns it when it works", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(100 * DAY);
		const id = "silent-rest";
		chats(id);
		rest([id], DAY - 60_000);
		const hub = phone();
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
		expect(hub.time(id)).toBeUndefined();
		await act(() => vi.advanceTimersByTimeAsync(61_000));
		await act(() => vi.advanceTimersByTimeAsync(5_000));
		expect(result.current.projected.finished).toHaveLength(1);
		expect(hub.time(id)).toBe(99 * DAY + 60_000);
		await act(async () => useAgentAttention.setState({ displayStates: { [id]: "working" }, restingSince: {} }));
		expect(result.current.projected.finished).toHaveLength(0);
		expect(hub.time(id)).toBeUndefined();
	});

	it("keeps an agent nobody wrote to while its result is unread", async () => {
		const id = "silent-unread";
		chats(id);
		rest([id], 50 * DAY);
		useAgentAttention.setState({ turns: { [id]: { terminalEpoch: id, completed: 1 } }, watchedFinishes: { [id]: id } });
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it.each(["gone", "no turn on the page", "not reported"])("folds an agent whose last turn can't be read (%s) after a week at rest", async (reason) => {
		vi.useFakeTimers();
		vi.setSystemTime(100 * DAY);
		const id = `unreadable-${reason}`;
		chats(id);
		if (reason === "not reported") useStore.setState({ structuredAgentRuntimeTiers: {} });
		if (reason === "no turn on the page") listed.tail.mockResolvedValue({ ...answer(id), rows: [] });
		else listed.tail.mockRejectedValue(new Error("gone"));
		rest([id], 7 * DAY - 60_000);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
		await act(() => vi.advanceTimersByTimeAsync(61_000));
		expect(result.current.projected.finished).toHaveLength(1);
	});

	it("reads a long resting agent again after a failed read, and returns it when its turn failed", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(100 * DAY);
		const id = "unreadable-once";
		chats(id);
		listed.tail.mockRejectedValueOnce(new Error("timeout")).mockResolvedValue(answer(id, "turn_failed"));
		rest([id], 8 * DAY);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(1);
		await act(() => vi.advanceTimersByTimeAsync(60_000));
		await act(async () => useStore.setState(({ agents }) => ({ agents: [...agents] })));
		expect(listed.tail).toHaveBeenCalledTimes(2);
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it("drops a long rest's unread turn as soon as the agent works", async () => {
		const id = "unreadable-works";
		chats(id);
		listed.tail.mockRejectedValue(new Error("gone"));
		rest([id], 8 * DAY);
		const work = renderHook(useList);
		await act(async () => {});
		expect(work.result.current.projected.finished).toHaveLength(1);
		work.unmount();
		act(() => useAgentAttention.setState({ displayStates: { [id]: "working" } }));
		act(() => useAgentAttention.setState({ displayStates: { [id]: "exited" } }));
		let release!: () => void;
		const held = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async () => { await held; return answer(id, "turn_failed"); });
		const { result } = renderHook(useList);
		expect(result.current.projected.finished).toHaveLength(0);
		await act(async () => release());
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it("keeps a long resting agent whose last turn failed", async () => {
		const id = "long-failed";
		chats(id);
		listed.tail.mockResolvedValue(answer(id, "turn_failed"));
		rest([id], 50 * DAY);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(listed.tail).toHaveBeenCalledTimes(1);
		expect(result.current.projected.finished).toHaveLength(0);
		expect(turnWasStopped(workRowKeyOf(useStore.getState().agents[0]))).toBe(false);
	});

	it("folds a Chat whose last turn was stopped after a week at rest, and says why it stays before (#4436)", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(100 * DAY);
		const id = "stopped-chat";
		chats(id);
		listed.tail.mockResolvedValue(answer(id, "turn_canceled"));
		const [agent] = useStore.getState().agents;
		const at = 94 * DAY;
		rest([id], 6 * DAY);
		const hub = phone();
		const early = renderHook(useList);
		await act(async () => {});
		expect(early.result.current.projected.finished).toHaveLength(0);
		expect(turnWasStopped(workRowKeyOf(agent))).toBe(true);
		expect([hub.time(id), hub.stopped(id)]).toEqual([undefined, at]);
		early.unmount();
		vi.setSystemTime(102 * DAY);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(1);
		expect(await result.current.stillFinished(result.current.projected.finished[0])).toBe(true);
		expect(turnWasStopped(workRowKeyOf(agent))).toBe(false);
		expect([hub.time(id), hub.stopped(id)]).toEqual([at, undefined]);
	});

	it("forgets the stop once its agent works again (#4436)", async () => {
		const id = "stopped-works";
		chats(id);
		listed.tail.mockResolvedValue(answer(id, "turn_canceled"));
		const hub = phone();
		renderHook(useList);
		await act(async () => {});
		const [agent] = useStore.getState().agents;
		expect(turnWasStopped(workRowKeyOf(agent))).toBe(true);
		expect(hub.stopped(id)).toBe(1_000);
		await act(async () => useAgentAttention.setState({ displayStates: { [id]: "working" } }));
		expect(hub.stopped(id)).toBeUndefined();
		listed.tail.mockResolvedValue(answer(id));
		await act(async () => useAgentAttention.setState({ displayStates: { [id]: "waiting" } }));
		expect(turnWasStopped(workRowKeyOf(agent))).toBe(false);
		expect(hub.stopped(id)).toBeUndefined();
	});

	it("keeps a terminal agent without a final answer, and claims no stop (#4436)", async () => {
		const id = "terminal-no-answer";
		vi.spyOn(conversations, "readProviderConversationTranscript").mockResolvedValue({
			schemaVersion: 1, provider: "codex", conversationId: id, historyComplete: true, entries: [], finalResponse: null,
		});
		useStore.setState({ agents: [terminal(id).agent], sessionAgentRuntimeState: {} });
		rest([id], 50 * DAY);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
		expect(turnWasStopped(workRowKeyOf(useStore.getState().agents[0]))).toBe(false);
	});

	it("folds terminals after a week at rest whose history is gone, cut or on a server", async () => {
		const agents = ["no-file", "cut", "server"].map((id) => terminal(id).agent);
		agents[2] = agentFixture({ id: "server", sessionId: "server" });
		vi.spyOn(conversations, "readProviderConversationTranscript").mockImplementation(async (_provider, id) => {
			if (id === "no-file") throw new Error("not found");
			return { schemaVersion: 1, provider: "codex", conversationId: id, historyComplete: false, entries: [], finalResponse: null };
		});
		useStore.setState({ agents, sessionAgentRuntimeState: {} });
		const ids = agents.map(({ id }) => id);
		vi.useFakeTimers();
		vi.setSystemTime(100 * DAY);
		rest(ids, 6 * DAY);
		const early = renderHook(useList);
		await act(async () => {});
		expect(early.result.current.projected.finished).toHaveLength(0);
		early.unmount();
		vi.setSystemTime(102 * DAY);
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(3);
	});

	it("needs Work open after the full day, even if it was open earlier", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(1_000 + 86_400_000 - 60_000);
		const id = "after-day";
		chats(id);
		const hub = phone();
		const early = renderHook(useList);
		early.unmount();
		await act(() => vi.advanceTimersByTimeAsync(61_000));
		expect(listed.tail).not.toHaveBeenCalled();
		expect(hub.time(id)).toBeUndefined();
		renderHook(useList);
		await act(async () => {});
		expect(hub.time(id)).toBe(1_000);
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it("uses the corrected time even if Work was still reading that turn", async () => {
		const id = "in-flight";
		chats(id);
		let release!: () => void;
		const held = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async () => { await held; return answer(id); });
		const hub = phone();
		const work = renderHook(useList);
		const [dm] = listed.rows;
		listed.rows = [{ ...dm, newest: { ...dm.newest, atMs: 1_300 } }];
		work.rerender();
		hub.rerender();
		await act(async () => release());
		expect(hub.time(id)).toBe(1_300);
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it("does not build another layout on an equivalent feed before Work ever opens", () => {
		const local = chats("never-open");
		const build = vi.spyOn(layout, "buildSidebarLayout");
		const hub = phone();
		expect(build).toHaveBeenCalledTimes(1);
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: structuredClone(local) } }));
		expect(build).toHaveBeenCalledTimes(1);
		expect(hub.send).toHaveBeenCalledTimes(1);
		expect(listed.tail).not.toHaveBeenCalled();
	});

	it("publishes the other 299 confirmations after five seconds while one Chat is slow", async () => {
		vi.useFakeTimers();
		chats("slow", 300);
		let release!: () => void;
		const held = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async ({ interactionSessionId: id }) => {
			if (listed.tail.mock.calls.length === 300) await held;
			return answer(id);
		});
		const hub = phone();
		const count = () => Object.values(hub.placements()).filter((seat) => seat.presentation?.settledAtMs === 1_000).length;
		renderHook(useList);
		try {
			await act(async () => {});
			expect(listed.tail).toHaveBeenCalledTimes(300);
			await act(() => vi.advanceTimersByTimeAsync(4_999));
			expect(hub.send).toHaveBeenCalledTimes(1);
			await act(() => vi.advanceTimersByTimeAsync(1));
			expect(count()).toBe(299);
			await act(() => vi.advanceTimersByTimeAsync(10_000));
			expect(hub.send).toHaveBeenCalledTimes(2);
		} finally {
			await act(async () => release());
		}
		expect(count()).toBe(300);
		expect(hub.send).toHaveBeenCalledTimes(3);
		expect(listed.tail).toHaveBeenCalledTimes(300);
	});

	it.each([{ seq: 2, atMs: 1_300 }, { seq: 1, atMs: 900 }])("updates a matching turn's message to $atMs without reading again", async (change) => {
		const id = `replace-${change.seq}`;
		chats(id);
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		expect(hub.time(id)).toBe(1_000);
		const [dm] = listed.rows;
		listed.rows = [{ ...dm, newest: { ...dm.newest, ...change } }];
		work.rerender();
		hub.rerender();
		expect(hub.time(id)).toBe(change.atMs);
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it("sends one changed layout for 300 confirmations and none for an equivalent feed", async () => {
		const local = chats("send", 300);
		const build = vi.spyOn(layout, "buildSidebarLayout");
		let release!: () => void;
		const last = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async ({ interactionSessionId: id }) => {
			if (listed.tail.mock.calls.length === 300) await last;
			return answer(id);
		});
		const hub = phone();
		expect(hub.send).toHaveBeenCalledTimes(1);
		expect(listed.tail).not.toHaveBeenCalled();
		const work = renderHook(useList);
		await act(async () => {});
		expect(listed.tail).toHaveBeenCalledTimes(300);
		expect(hub.send).toHaveBeenCalledTimes(1);
		await act(async () => release());
		expect(Object.values(hub.placements()).filter((seat) => seat.presentation?.settledAtMs === 1_000)).toHaveLength(300);
		expect(hub.send).toHaveBeenCalledTimes(2);
		work.unmount();
		build.mockClear();
		await act(async () => useStore.setState({ structuredAgentRuntimeTiers: { local: structuredClone(local) } }));
		expect(build).not.toHaveBeenCalled();
		expect(hub.send).toHaveBeenCalledTimes(2);
		expect(listed.tail).toHaveBeenCalledTimes(300);
	});

	it("retains a confirmation with Work closed only for its message and turn", async () => {
		const local = chats("kept", 3);
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		work.unmount();
		expect(hub.time("kept-0")).toBe(1_000);
		listed.rows = listed.rows.map((row, i) => i ? row : { ...row, newest: { ...row.newest, seq: 3, atMs: 1_001 } });
		hub.rerender();
		expect(hub.time("kept-0")).toBeUndefined();
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: {
			...local, "kept-1": { ...local["kept-1"], turnCompletedSequence: "2" },
		} } }));
		expect(hub.time("kept-1")).toBeUndefined();
		act(() => useAgentAttention.setState({ displayStates: { "kept-2": "working" } }));
		act(() => useAgentAttention.setState({ displayStates: { "kept-2": "waiting" } }));
		expect(hub.time("kept-2")).toBeUndefined();
		expect(listed.tail).toHaveBeenCalledTimes(3);
	});

	it("withdraws the time when a different direct conversation takes the row", async () => {
		chats("another");
		const hub = phone();
		const work = renderHook(useList);
		await act(async () => {});
		work.unmount();
		expect(hub.time("another")).toBe(1_000);
		const previous = listed.rows[0];
		listed.rows = [{
			...previous, key: "local newer", conversation: "newer", newest: { ...previous.newest, atMs: 2_000 },
		}, previous];
		hub.rerender();
		expect(hub.time("another")).toBeUndefined();
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it.each(["turn_canceled", "turn_failed", "question", "lost"])("withdraws the phone value on %s", async (reason) => {
		const id = `reject-${reason}`;
		const local = chats(id);
		const hub = phone();
		renderHook(useList);
		await act(async () => {});
		expect(hub.time(id)).toBe(1_000);
		const next = reason === "lost"
			? { ...answer(id, "session_exited", JSON.stringify({ kind: "codex_cloud_contact_lost", reason: "offline", cause: "timeout" })),
				place: { kind: "cloud" } }
			: reason === "question" ? { ...answer(id), pendingRequests: [{}] } : answer(id, reason);
		listed.tail.mockResolvedValue(next);
		if (reason === "turn_canceled" || reason === "turn_failed") {
			act(() => useAgentAttention.setState({ displayStates: { [id]: reason === "turn_failed" ? "error" : "working" } }));
			if (reason === "turn_canceled") {
				await act(async () => useAgentAttention.setState({ displayStates: { [id]: "waiting" } }));
			}
		} else {
			const change = reason === "question" ? { attention: "input_required" as const } : { lifecycle: "exited" as const };
			await act(async () => useStore.setState({ structuredAgentRuntimeTiers: { local: {
				[id]: { ...local[id], ...change },
			} } }));
		}
		expect(hub.time(id)).toBeUndefined();
		expect(useStore.getState().structuredAgentRuntimeTiers.local?.[id].turnCompletedSequence).toBe("1");
	});

	it("folds an answer read only in Work even when Spaces watched the finish", async () => {
		chats("watched");
		useAgentAttention.setState({
			turns: { watched: { terminalEpoch: "observed", completed: 1 } },
			watchedFinishes: { watched: "observed" },
		});
		const { result, rerender } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(1);
		expect(await result.current.stillFinished(result.current.projected.finished[0])).toBe(true);
		act(() => useAgentAttention.setState({ waitsForLead: { watched: true } }));
		expect(result.current.projected.finished).toHaveLength(0);
		listed.rows = [{ ...listed.rows[0], unread: 1 }];
		act(() => useAgentAttention.setState({ waitsForLead: {} }));
		rerender();
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it.each(["turn_canceled", "turn_failed"])("folds an ended Chat after %s", async (state) => {
		chats(state, 1, true);
		listed.tail.mockResolvedValue(answer(state, state));
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(1);
		expect(await result.current.stillFinished(result.current.projected.finished[0])).toBe(true);
	});

	it("protects a result only Spaces can mark read when there is no direct conversation", () => {
		useStore.setState({ agents: [agentFixture({ id: "alone" })] });
		useAgentAttention.setState({ displayStates: { alone: "exited" },
			turns: { alone: { terminalEpoch: "one", completed: 1 } }, watchedFinishes: { alone: "one" } });
		const { result } = renderHook(useList);
		expect(result.current.projected.finished).toHaveLength(0);
		act(() => useAgentAttention.setState({ readMarks: { alone: { one: 1 } } }));
		expect(result.current.projected.finished).toHaveLength(1);
	});

	it.each([true, false])("keeps a lost cloud turn after exit and session_ready (direct conversation %s)", async (direct) => {
		const id = direct ? "lost" : "lost-alone";
		chats(id, 1, true);
		if (!direct) listed.rows = [];
		const lost = answer(id, "session_exited", JSON.stringify({
			kind: "codex_cloud_contact_lost", reason: "offline", cause: "timeout",
		}));
		listed.tail.mockResolvedValue({ ...lost, place: { kind: "cloud" },
			rows: [...lost.rows, ...answer(id, "session_ready").rows] });
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it("keeps the confirmation open and cleans all 300 Chats across equivalent feed snapshots", async () => {
		const local = chats("snapshot", 300, true);
		const snapshot = () => useStore.setState({ structuredAgentRuntimeTiers: { local: structuredClone(local) } });
		const hide = vi.spyOn(actions, "changeWorkRow").mockResolvedValue();
		const remove = vi.fn(async () => {
			if (remove.mock.calls.length === 1) snapshot();
		});
		const counts: number[] = [];
		render(<List counts={counts} remove={remove} />);
		await act(async () => {});
		expect(counts[counts.length - 1]).toBe(300);
		counts.length = 0;
		fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.cleanUpLabel") }));
		const dialog = screen.getByRole("dialog");
		await act(async () => snapshot());
		expect(counts.every((count) => count === 300)).toBe(true);
		expect(screen.getByRole("dialog")).toBe(dialog);
		expect(listed.tail).toHaveBeenCalledTimes(300);
		await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.confirmAction") })));
		expect(remove).toHaveBeenCalledTimes(300);
		expect(hide).toHaveBeenCalledTimes(300);
		// Each Chat is asked once more right before its removal.
		expect(listed.tail).toHaveBeenCalledTimes(600);
	});

	it("reopens the list with its verdict on the first render and no second read", async () => {
		chats("reopen");
		const first = renderHook(useList);
		await act(async () => {});
		expect(first.result.current.projected.finished).toHaveLength(1);
		first.unmount();
		const second = renderHook(useList);
		expect(second.result.current.projected.finished).toHaveLength(1);
		expect(listed.tail).toHaveBeenCalledTimes(1);
	});

	it("reads again after a turn that was cut off while the list was closed", async () => {
		chats("cut-off");
		const first = renderHook(useList);
		await act(async () => {});
		expect(first.result.current.projected.finished).toHaveLength(1);
		first.unmount();
		// The feed counts completed turns only: the sequence stays the same.
		useAgentAttention.setState({ displayStates: { "cut-off": "working" } });
		useAgentAttention.setState({ displayStates: { "cut-off": "waiting" } });
		listed.tail.mockResolvedValue(answer("cut-off", "turn_canceled"));
		const second = renderHook(useList);
		await act(async () => {});
		expect(listed.tail).toHaveBeenCalledTimes(2);
		expect(second.result.current.projected.finished).toHaveLength(0);
	});

	it("asks the Chat itself right before a removal", async () => {
		chats("missed");
		const { result } = renderHook(useList);
		await act(async () => {});
		const row = result.current.projected.finished[0];
		listed.tail.mockRejectedValueOnce(new Error("offline"));
		await expect(result.current.stillFinished(row)).rejects.toThrow("offline");
		expect(await result.current.stillFinished(row)).toBe(true);
		listed.tail.mockResolvedValueOnce(answer("missed", "turn_canceled"));
		await act(async () => expect(await result.current.stillFinished(row)).toBe(false));
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it("keeps a quiet verdict during a refresh but requires the current turn for removal", async () => {
		const local = chats("refresh");
		const { result } = renderHook(useList);
		await act(async () => {});
		const row = result.current.projected.finished[0];
		const check = result.current.stillFinished;
		let release!: () => void;
		listed.tail.mockReturnValueOnce(new Promise((resolve) => {
			release = () => resolve(answer("refresh", "turn_canceled"));
		}));
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: {
			refresh: { ...local.refresh, turnCompletedSequence: "2" },
		} } }));
		expect(result.current.projected.finished).toEqual([row]);
		expect(await check(row)).toBe(false);
		expect(await result.current.stillFinished(row)).toBe(false);
		await act(async () => release());
		expect(result.current.projected.finished).toHaveLength(0);
	});

	it("retries a failed read on the next list change after a minute", async () => {
		vi.useFakeTimers();
		chats("retry");
		listed.tail.mockRejectedValueOnce(new Error("timeout"));
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
		const update = () => useStore.setState(({ agents }) => ({ agents: [...agents] }));
		act(() => useAgentAttention.setState({ waitsForLead: { retry: true } }));
		act(() => useAgentAttention.setState({ waitsForLead: {} }));
		await act(async () => vi.advanceTimersByTimeAsync(59_999));
		await act(async () => update());
		expect(listed.tail).toHaveBeenCalledTimes(1);
		await act(async () => vi.advanceTimersByTimeAsync(1));
		expect(listed.tail).toHaveBeenCalledTimes(1);
		await act(async () => update());
		expect(listed.tail).toHaveBeenCalledTimes(2);
		expect(result.current.projected.finished).toHaveLength(1);
	});

	it("waits for a background command to end even when its turn count stays the same", async () => {
		vi.useFakeTimers();
		chats("background");
		const done = answer("background");
		const command = (state: string) => ({ item: { body: {
			type: "tool", name: "commandExecution", toolCallId: "build", state,
		} } });
		const rows = [command("running"), ...done.rows];
		listed.tail.mockResolvedValueOnce({ ...done, rows })
			.mockResolvedValueOnce({ ...done, rows: [...rows, command("completed")] });
		const { result } = renderHook(useList);
		await act(async () => {});
		expect(result.current.projected.finished).toHaveLength(0);
		await act(async () => vi.advanceTimersByTimeAsync(60_000));
		expect(listed.tail).toHaveBeenCalledTimes(1);
		await act(async () => useStore.setState(({ agents }) => ({ agents: [...agents] })));
		expect(result.current.projected.finished).toHaveLength(1);
	});

	it("checks 300 idle Chats once and discards a late answer after the feed changes", async () => {
		const local = chats("chat", 300);
		const agents = useStore.getState().agents;
		let release!: () => void;
		const response = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async ({ interactionSessionId: id }) => {
			await response;
			return answer(id);
		});
		const { result } = renderHook(useList);
		expect(listed.tail).toHaveBeenCalledTimes(8);
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: {
			...local, "chat-0": { ...local["chat-0"], activity: "working" },
		} } }));
		expect(listed.tail).toHaveBeenCalledTimes(8);
		await act(async () => release());
		expect(result.current.projected.finished).toHaveLength(299);
		await act(async () => useStore.setState({ agents: [...agents] }));
		expect(listed.tail).toHaveBeenCalledTimes(300);
	});

	it("folds on the shared clock without changing the open conversation and returns on work or a message", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(1_000 + 86_400_000 - 60_000);
		const agent = agentFixture({ id: "cloud", interactionProfile: {
			schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "chat",
		} });
		const key = workRowKeyOf(agent);
		const cloud = {
			agentId: agent.id, interactionSessionId: "chat", timelineEpoch: "epoch", turnCompletedSequence: "1",
			lifecycle: "running", activity: "waiting", attention: "none",
		} as const;
		listed.tail.mockResolvedValue({
			binding: { agentId: agent.id, interactionSessionId: "chat", timelineEpoch: "epoch", providerId: "codex" },
			rows: [{ item: { body: { type: "lifecycle", state: "turn_completed" } } }],
			place: { kind: "cloud" }, pendingRequests: [], activeTurn: null, latestFailure: null,
		});
		useStore.setState({ agents: [agent], structuredAgentRuntimeTiers: { local: { cloud } } });
		useAgentAttention.setState({ displayStates: { cloud: "waiting" } });
		const dm = talk(agent.id, "p-cloud");
		const hub = phone();
		listed.rows = [talk("other", "p-other"), dm];
		useWorkConversationStore.setState({ selected: key, columns: [key] });
		const { result, rerender } = renderHook(useList);
		const finished = () => result.current.projected.finished.map((row) => row.key);
		expect(finished()).toEqual([]);
		expect(listed.tail).not.toHaveBeenCalled();
		await act(() => vi.advanceTimersByTimeAsync(61_000));
		expect(finished()).toEqual([key]);
		expect(hub.time("cloud")).toBe(dm.newest.atMs);
		expect(result.current.selected?.key).toBe(key);
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: key, columns: [key] });
		const projection = result.current.projected;
		await act(() => vi.advanceTimersByTimeAsync(65_000));
		expect(result.current.projected).toBe(projection);
		expect(listed.tail).toHaveBeenCalledTimes(1);
		const confirmed = result.current.stillFinished;
		const row = projection.finished[0];
		expect(await confirmed(row)).toBe(true);
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: { cloud: { ...cloud, activity: "working" } } } }));
		expect(finished()).toEqual([]);
		expect(await confirmed(row)).toBe(false);
		await act(async () => useStore.setState({ structuredAgentRuntimeTiers: { local: { cloud } } }));
		expect(finished()).toEqual([key]);
		act(() => useAgentAttention.setState({
			turns: { cloud: { terminalEpoch: "epoch", completed: 1 } }, readMarks: { cloud: { epoch: 0 } },
		}));
		expect(finished()).toEqual([key]);
		await act(async () => useAgentAttention.setState({ readMarks: { cloud: { epoch: 1 } } }));
		expect(finished()).toEqual([key]);
		listed.rows = [{ ...dm, newest: { ...dm.newest, author: "person", seq: 3, atMs: Date.now() } }];
		expect(await confirmed(row)).toBe(false);
		rerender();
		expect(finished()).toEqual([]);
	});

	it("reads terminal transcripts one at a time after Chats", async () => {
		chats("priority");
		const terminals = ["native-a", "native-b"].map(terminal);
		listed.rows = [...terminals.map(({ agent }) => talk(agent.id, `p-${agent.id}`)), ...listed.rows];
		useStore.setState(({ agents }) => ({
			agents: [...terminals.map(({ agent }) => agent), ...agents],
			sessionAgentRuntimeState: Object.fromEntries(terminals.map(({ agent, host }) => [agent.id, host])),
		}));
		useAgentAttention.setState({ displayStates: { priority: "waiting", "native-a": "waiting", "native-b": "waiting" } });
		const events: string[] = [];
		listed.tail.mockImplementation(async () => {
			await Promise.resolve();
			events.push("Chat done");
			return answer("priority");
		});
		vi.spyOn(conversations, "readProviderConversationTranscript").mockImplementation(async (_, conversationId) => {
			events.push("start");
			await Promise.resolve();
			events.push("end");
			return { schemaVersion: 1, provider: "codex", conversationId, historyComplete: true,
				entries: [{ role: "agent", text: "Done" }], finalResponse: "Done" };
		});
		const { result } = renderHook(useList);
		await act(async () => {});
		const hub = phone();
		expect(hub.time("native-a")).toBe(1_000);
		expect(hub.time("priority")).toBe(1_000);
		expect(events).toEqual(["Chat done", "start", "end", "start", "end"]);
		expect(result.current.projected.finished).toHaveLength(3);
	});

	it("uses the final native answer through rest, wake, update restart and account move", async () => {
		const transcript = vi.spyOn(conversations, "readProviderConversationTranscript").mockResolvedValue({
			schemaVersion: 1, provider: "codex", conversationId: "native", historyComplete: true,
			entries: [{ role: "agent", text: "Done" }], finalResponse: "Done",
		});
		const start = (terminalEpoch: string, accountId: string) => {
			const identity = {
				...stopFenceFixture({ terminalEpoch }), sessionId: "session-1", workspaceId: "workspace-1",
				schemaVersion: 1 as const, revision: "1", observedThroughOutputSeq: "1", source: "provider_event" as const,
				providerId: "codex" as const, conversationId: "native",
			};
			const agent = managedAgentFixture({ id: "term", accountId, runtimeBinding: managedBindingFixture({ conversationIdentity: identity }) });
			useStore.setState({ agents: [agent], sessionAgentRuntimeState: {
				[agent.sessionId]: { ...identity, lifecycle: "running", activity: "waiting", attention: "none", turnCompletedCount: "0" },
			}, sessionActivity: { [agent.sessionId]: { at: Date.now(), text: "restart" } } });
			useAgentAttention.setState({ displayStates: { term: "waiting" }, restingSince: {} });
		};
		listed.rows = [talk("term", "p-term")];
		start("initial", "one");
		const { result } = renderHook(useList);
		const folded = () => result.current.projected.finished.length;
		await act(async () => {});
		expect(folded()).toBe(1);
		await act(async () => {
			useStore.setState({ sessionAgentRuntimeState: {} });
			useAgentAttention.setState({ displayStates: { term: "exited" }, restingSince: { term: Date.now() } });
		});
		expect(folded()).toBe(1);
		for (const epoch of ["wake", "update", "move", "recovery"]) {
			await act(async () => start(epoch, epoch === "move" ? "two" : "one"));
			expect(folded(), epoch).toBe(1);
		}
		act(() => useAgentAttention.setState({ displayStates: { term: "working" } }));
		expect(folded()).toBe(0);
		transcript.mockResolvedValueOnce({ schemaVersion: 1, provider: "codex", conversationId: "native", historyComplete: true, entries: [], finalResponse: null });
		await act(async () => start("interrupted", "two"));
		expect(folded()).toBe(0);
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
