// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { useWorkListProjection } from "@/components/work/useWorkListProjection";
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

describe("Work conversations with an agent", () => {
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

	function useList() {
		const list = useWorkConversations();
		return { ...useWorkListProjection(list), selected: list.selected };
	}

	it("checks 300 idle Chats once and discards a late answer after the feed changes", async () => {
		const agents = Array.from({ length: 300 }, (_, index) => {
			const id = `chat-${index}`;
			return agentFixture({ id, sessionId: id, interactionProfile: {
				schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: id,
			} });
		});
		const local = Object.fromEntries(agents.map(({ id }) => [id, {
			agentId: id, interactionSessionId: id, timelineEpoch: id, turnCompletedSequence: "1",
			activity: "waiting", lifecycle: "running", attention: "none",
		} as const]));
		listed.rows = agents.map(({ id }) => talk(id, `p-${id}`));
		useStore.setState({ agents, structuredAgentRuntimeTiers: { local } });
		useAgentAttention.setState({ displayStates: Object.fromEntries(agents.map(({ id }) => [id, "waiting"])) });
		let release!: () => void;
		const response = new Promise<void>((resolve) => { release = resolve; });
		listed.tail.mockImplementation(async ({ interactionSessionId: id }) => {
			await response;
			return {
				binding: { agentId: id, interactionSessionId: id, timelineEpoch: id, providerId: "codex" },
				rows: [{ item: { body: { type: "lifecycle", state: "turn_completed" } } }],
				pendingRequests: [], activeTurn: null, latestFailure: null,
			};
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
		listed.rows = [talk("other", "p-other"), dm];
		useWorkConversationStore.setState({ selected: key, columns: [key] });
		const { result, rerender } = renderHook(useList);
		const finished = () => result.current.projected.finished.map((row) => row.key);
		expect(finished()).toEqual([]);
		expect(listed.tail).not.toHaveBeenCalled();
		await act(() => vi.advanceTimersByTimeAsync(61_000));
		expect(finished()).toEqual([key]);
		expect(result.current.selected?.key).toBe(key);
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: key, columns: [key] });
		const projection = result.current.projected;
		await act(() => vi.advanceTimersByTimeAsync(65_000));
		expect(result.current.projected).toBe(projection);
		expect(listed.tail).toHaveBeenCalledTimes(1);
		const confirmed = result.current.stillFinished;
		const row = projection.finished[0];
		expect(confirmed(row)).toBe(true);
		act(() => useStore.setState({ structuredAgentRuntimeTiers: { local: { cloud: { ...cloud, activity: "working" } } } }));
		expect(finished()).toEqual([]);
		expect(confirmed(row)).toBe(false);
		await act(async () => useStore.setState({ structuredAgentRuntimeTiers: { local: { cloud } } }));
		expect(finished()).toEqual([key]);
		act(() => useAgentAttention.setState({
			turns: { cloud: { terminalEpoch: "epoch", completed: 1 } }, readMarks: { cloud: { epoch: 0 } },
		}));
		expect(finished()).toEqual([]);
		await act(async () => useAgentAttention.setState({ readMarks: { cloud: { epoch: 1 } } }));
		expect(finished()).toEqual([key]);
		listed.rows = [{ ...dm, newest: { ...dm.newest, author: "person", seq: 3, atMs: Date.now() } }];
		expect(confirmed(row)).toBe(false);
		rerender();
		expect(finished()).toEqual([]);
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
