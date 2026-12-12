// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { MirroredAgentRuntime } from "@/lib/sessions/runtime/mirroredAgentRuntime";
import { resetFrameBudgetSchedulerForTest } from "@/lib/scheduling/frameBudgetScheduler";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { mainWindowMirrorBus } from "@/test/mainWindowMirrorBus";
import type { Agent } from "@/types";
import { agentRuntimeWindowMirror } from "./agentRuntimeWindowMirror";
import {
	MAIN_WINDOW_MIRROR_COALESCE_MS,
	MAIN_WINDOW_MIRROR_FRESHNESS_MS,
	MAIN_WINDOW_MIRROR_REPEAT_MS,
	type MainWindowMirrorTransport,
	withdrawMainWindowFacts,
} from "./mainWindowMirror";

/** A Claude agent bound to a managed Host session, with the conversation
 * its Host projected for `terminalEpoch`. */
function claudeAgent(id: string, terminalEpoch: string): Agent {
	const session = { sessionId: `session-${id}`, workspaceId: "workspace-1" };
	const fence = stopFenceFixture({ terminalEpoch });
	return managedAgentFixture({
		id,
		provider: "claude",
		sessionId: session.sessionId,
		runtimeBinding: managedBindingFixture({
			...session,
			createIdempotencyKey: `create-${id}`,
			stopFence: fence,
			conversationIdentity: {
				schemaVersion: 1,
				...session,
				...fence,
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
				providerId: "claude",
				conversationId: `conversation-${id}`,
			},
		}),
	});
}

const working = (
	terminalEpoch: string,
	revision = "4",
): HmuxAgentRuntimeState => ({
	terminalEpoch,
	revision,
	observedThroughOutputSeq: revision,
	lifecycle: "running",
	activity: "working",
	attention: "none",
	source: "provider_event",
});

const bus = () => mainWindowMirrorBus<MirroredAgentRuntime>();
const follow = (transport: MainWindowMirrorTransport) =>
	agentRuntimeWindowMirror.follow(async () => {}, transport);
const stops: Array<() => void> = [];

beforeEach(() => {
	vi.useFakeTimers();
	resetFrameBudgetSchedulerForTest();
	useStore.setState({
		agents: [],
		agentActivity: {},
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		hmuxSessionMetadata: {},
	});
	useAgentAttention.setState({ displayStates: {} });
});

afterEach(() => {
	for (const stop of stops.splice(0).reverse()) stop();
	vi.useRealTimers();
	resetFrameBudgetSchedulerForTest();
});

describe("the main window", () => {
	it("publishes what it observes once per burst, and nothing while it holds", async () => {
		const { transport, published } = bus();
		stops.push(agentRuntimeWindowMirror.publish(transport));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published).toEqual([{ observed: [], exitedAgentIds: [] }]);

		const observation = useStore
			.getState()
			.beginSessionAgentRuntimeObservation("session-live");
		for (const revision of ["1", "2", "3"]) {
			observation.publish(working("epoch-live", revision));
		}
		// Converged from an inspection: nothing here vouches for it.
		useStore
			.getState()
			.setSessionAgentRuntimeState("session-other", working("epoch-other"));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published).toHaveLength(2);
		expect(published[1]).toEqual({
			observed: [
				{ sessionId: "session-live", state: working("epoch-live", "3") },
			],
			exitedAgentIds: [],
		});

		useStore.getState().setSessionCwd("session-live", "/repo");
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published).toHaveLength(2);
	});

	it("repeats what it vouches for and answers a window that asks", async () => {
		const { transport, published, requestListeners } = bus();
		useStore.setState({ agents: [claudeAgent("ended", "epoch-ended")] });
		useStore.getState().setAgentActivity("ended", "exited");
		stops.push(agentRuntimeWindowMirror.publish(transport));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published[published.length - 1]).toEqual({
			observed: [],
			exitedAgentIds: ["ended"],
		});

		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS + 400);
		expect(published).toHaveLength(2);

		for (const listener of requestListeners) listener();
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published).toHaveLength(3);
	});

	it("withdraws every state as it closes, keeps its exits, and publishes again if it stays", async () => {
		const { transport, published } = bus();
		useStore.setState({ agents: [claudeAgent("ended", "epoch-ended")] });
		useStore.getState().setAgentActivity("ended", "exited");
		useStore
			.getState()
			.beginSessionAgentRuntimeObservation("session-live")
			.publish(working("epoch-live"));
		stops.push(agentRuntimeWindowMirror.publish(transport));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published[published.length - 1]?.observed).toHaveLength(1);

		await withdrawMainWindowFacts();
		expect(published[published.length - 1]).toEqual({
			observed: [],
			exitedAgentIds: ["ended"],
		});

		// The close failed: the next repeat vouches again.
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS + 400);
		expect(published[published.length - 1]?.observed).toHaveLength(1);
	});

	it("withdraws as its page goes away and as it stops", async () => {
		const { transport, published } = bus();
		useStore
			.getState()
			.beginSessionAgentRuntimeObservation("session-live")
			.publish(working("epoch-live"));
		const stop = agentRuntimeWindowMirror.publish(transport);
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);

		window.dispatchEvent(new Event("pagehide"));
		await vi.advanceTimersByTimeAsync(0);
		expect(published[published.length - 1]).toEqual({
			observed: [],
			exitedAgentIds: [],
		});

		useStore
			.getState()
			.beginSessionAgentRuntimeObservation("session-other")
			.publish(working("epoch-other"));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		expect(published[published.length - 1]?.observed).toHaveLength(2);
		stop();
		await vi.advanceTimersByTimeAsync(0);
		expect(published[published.length - 1]).toEqual({
			observed: [],
			exitedAgentIds: [],
		});
		// A stopped publisher withdraws nothing more.
		const count = published.length;
		await withdrawMainWindowFacts();
		expect(published).toHaveLength(count);
	});

	it("stops repeating once it vouches for nothing", async () => {
		const { transport, published } = bus();
		stops.push(agentRuntimeWindowMirror.publish(transport));
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_COALESCE_MS);
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_REPEAT_MS * 3);
		expect(published).toHaveLength(1);
	});
});

describe("another workspace window", () => {
	const live = claudeAgent("live", "epoch-live");
	const ended = claudeAgent("ended", "epoch-ended");

	function displayState(agentId: string) {
		return useAgentAttention.getState().displayStates[agentId];
	}

	function record(agent: Agent) {
		const runtime =
			useStore.getState().sessionAgentRuntimeState[agent.sessionId];
		return nativeConversationRecord(
			agent,
			runtime,
			displayState(agent.id) ?? "unknown",
		);
	}

	beforeEach(() => {
		useStore.setState({ agents: [live, ended] });
		stops.push(installAgentAttentionWatch());
	});

	it("reads Status unavailable and shows no conversation while it holds nothing", () => {
		expect(displayState(live.id)).toBe("unknown");
		expect(displayState(ended.id)).toBe("unknown");
		expect(record(live)).toBeUndefined();
		expect(record(ended)).toBeUndefined();
	});

	it("reads the main window's Host state and shows each agent's conversation", async () => {
		const { transport, deliver } = bus();
		stops.push(follow(transport));
		await vi.advanceTimersByTimeAsync(0);
		deliver({
			observed: [{ sessionId: live.sessionId, state: working("epoch-live") }],
			exitedAgentIds: [ended.id],
		});

		expect(displayState(live.id)).toBe("working");
		expect(record(live)).toMatchObject({
			kind: "live",
			terminalEpoch: "epoch-live",
			working: true,
			source: { conversationId: "conversation-live" },
		});
		expect(displayState(ended.id)).toBe("exited");
		expect(record(ended)).toMatchObject({
			kind: "ended",
			source: { conversationId: "conversation-ended" },
		});
	});

	it("goes back to Status unavailable when the main window stops vouching", async () => {
		const { transport, deliver } = bus();
		stops.push(follow(transport));
		await vi.advanceTimersByTimeAsync(0);
		const runtime = {
			observed: [{ sessionId: live.sessionId, state: working("epoch-live") }],
			exitedAgentIds: [],
		};
		deliver(runtime);
		expect(displayState(live.id)).toBe("working");

		// The main window's stream reconnects.
		deliver({ observed: [], exitedAgentIds: [] });
		expect(displayState(live.id)).toBe("unknown");

		// Or it stops repeating altogether.
		deliver(runtime);
		await vi.advanceTimersByTimeAsync(MAIN_WINDOW_MIRROR_FRESHNESS_MS);
		expect(displayState(live.id)).toBe("unknown");
	});

	it("reads Status unavailable at once when the main window is destroyed", async () => {
		const { transport, deliver, destroyMain } = bus();
		stops.push(follow(transport));
		await vi.advanceTimersByTimeAsync(0);
		deliver({
			observed: [{ sessionId: live.sessionId, state: working("epoch-live") }],
			exitedAgentIds: [ended.id],
		});
		expect(displayState(live.id)).toBe("working");

		destroyMain();
		expect(displayState(live.id)).toBe("unknown");
		// Its conversation stays on screen, as in the main window while a
		// stream reconnects, but it no longer reads working.
		expect(record(live)).toMatchObject({ kind: "live", working: false });
		// The exit the main window recorded stays one.
		expect(displayState(ended.id)).toBe("exited");
	});

	it("drops a publication it cannot read whole", async () => {
		const { transport, deliver } = bus();
		stops.push(follow(transport));
		await vi.advanceTimersByTimeAsync(0);
		const sample = {
			sessionId: live.sessionId,
			state: working("epoch-live"),
		};
		for (const payload of [
			null,
			{ observed: [sample] },
			{ observed: [sample, { ...sample, sessionId: "" }], exitedAgentIds: [] },
			{
				observed: [sample, { sessionId: "s2", state: { revision: "1" } }],
				exitedAgentIds: [],
			},
			{ observed: [sample], exitedAgentIds: ["agent\u0000"] },
		]) {
			deliver(payload);
		}
		expect(displayState(live.id)).toBe("unknown");
	});

	it("asks the main window for what it vouches for once it listens", async () => {
		const main = bus();
		const answered = vi.fn();
		main.requestListeners.add(answered);
		stops.push(follow(main.transport));
		await vi.advanceTimersByTimeAsync(0);
		expect(answered).toHaveBeenCalledOnce();
	});
});
