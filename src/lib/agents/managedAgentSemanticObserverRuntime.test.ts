import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ManagedAgentSemanticObserverClient } from "@/lib/agents/managedAgentSemanticObserverClient";
import { SEMANTIC_OBSERVER_STABLE_CONNECTION_MS } from "@/lib/agents/managedAgentSemanticObserverRetry";
import { installManagedAgentSemanticObserverRuntime } from "@/lib/agents/managedAgentSemanticObserverRuntime";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const agent = agentFixture({
	id: "agent-flapping",
	name: "flapping",
	projectId: "project-flapping",
	sessionId: "session-flapping",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-flapping",
		workspaceId: "workspace-flapping",
		stopFence: stopFenceFixture({ terminalEpoch: "terminal-a" }),
	}),
});

describe("managedAgentSemanticObserverRuntime reconnect backoff", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		useStore.setState({
			agents: [agent],
			sshHosts: [],
			hmuxSessionMetadata: {},
			agentActivity: {},
			sessionAgentRuntimeState: {},
		});
	});

	afterEach(() => {
		useStore.setState({
			agents: [],
			sshHosts: [],
			hmuxSessionMetadata: {},
			agentActivity: {},
			sessionAgentRuntimeState: {},
		});
		vi.useRealTimers();
	});

	it("backs off and exhausts when a stream disconnects immediately after attach", async () => {
		const disconnects: (() => void)[] = [];
		const connect = vi.fn(async (request) => {
			disconnects.push(request.onDisconnected);
			return {
				terminalEpoch: "terminal-a",
				close: vi.fn(async () => undefined),
			};
		});
		const client: ManagedAgentSemanticObserverClient = { connect };
		const stop = installManagedAgentSemanticObserverRuntime(
			client,
			() => undefined,
			() => () => undefined,
		);
		try {
			await vi.advanceTimersByTimeAsync(0);
			expect(connect).toHaveBeenCalledTimes(1);

			// First immediate disconnect waits 1s.
			disconnects[0]();
			await vi.advanceTimersByTimeAsync(999);
			expect(connect).toHaveBeenCalledTimes(1);
			await vi.advanceTimersByTimeAsync(1);
			expect(connect).toHaveBeenCalledTimes(2);

			// Second immediate disconnect backs off to 2s instead of resetting to 1s.
			disconnects[1]();
			await vi.advanceTimersByTimeAsync(1_999);
			expect(connect).toHaveBeenCalledTimes(2);
			await vi.advanceTimersByTimeAsync(1);
			expect(connect).toHaveBeenCalledTimes(3);

			// Third immediate disconnect backs off to 4s.
			disconnects[2]();
			await vi.advanceTimersByTimeAsync(3_999);
			expect(connect).toHaveBeenCalledTimes(3);
			await vi.advanceTimersByTimeAsync(1);
			expect(connect).toHaveBeenCalledTimes(4);

			// Remaining rapid disconnects exhaust the retry budget (1 initial + 10 retries = 11 total).
			for (const delayMs of [
				8_000, 16_000, 30_000, 30_000, 30_000, 30_000, 30_000,
			]) {
				disconnects[disconnects.length - 1]?.();
				await vi.advanceTimersByTimeAsync(delayMs);
			}
			expect(connect).toHaveBeenCalledTimes(11);
			// The 11th connection disconnecting immediately exhausts the budget: no more reconnects.
			disconnects[disconnects.length - 1]?.();
			await vi.advanceTimersByTimeAsync(120_000);
			expect(connect).toHaveBeenCalledTimes(11);
		} finally {
			stop();
		}
	});

	it("backs off when disconnect fires before connect resolves", async () => {
		const connect = vi.fn(async (request) => {
			request.onDisconnected();
			return {
				terminalEpoch: "terminal-a",
				close: vi.fn(async () => undefined),
			};
		});
		const client: ManagedAgentSemanticObserverClient = { connect };
		const stop = installManagedAgentSemanticObserverRuntime(
			client,
			() => undefined,
			() => () => undefined,
		);
		try {
			await vi.advanceTimersByTimeAsync(0);
			expect(connect).toHaveBeenCalledTimes(1);

			await vi.advanceTimersByTimeAsync(1_000);
			expect(connect).toHaveBeenCalledTimes(2);

			// Second disconnect during connect backs off to 2s, not 1s.
			await vi.advanceTimersByTimeAsync(1_000);
			expect(connect).toHaveBeenCalledTimes(2);
			await vi.advanceTimersByTimeAsync(1_000);
			expect(connect).toHaveBeenCalledTimes(3);
		} finally {
			stop();
		}
	});

	it("resets backoff once a connection stays attached past the stability window", async () => {
		const disconnects: (() => void)[] = [];
		const connect = vi.fn(async (request) => {
			disconnects.push(request.onDisconnected);
			return {
				terminalEpoch: "terminal-a",
				close: vi.fn(async () => undefined),
			};
		});
		const client: ManagedAgentSemanticObserverClient = { connect };
		const stop = installManagedAgentSemanticObserverRuntime(
			client,
			() => undefined,
			() => () => undefined,
		);
		try {
			await vi.advanceTimersByTimeAsync(0);
			expect(connect).toHaveBeenCalledTimes(1);

			// Two rapid disconnects bump backoff to 2s.
			disconnects[0]();
			await vi.advanceTimersByTimeAsync(1_000);
			expect(connect).toHaveBeenCalledTimes(2);
			disconnects[1]();
			await vi.advanceTimersByTimeAsync(2_000);
			expect(connect).toHaveBeenCalledTimes(3);

			// Staying healthy past the stability window resets failures to 0.
			await vi.advanceTimersByTimeAsync(SEMANTIC_OBSERVER_STABLE_CONNECTION_MS);
			disconnects[2]();
			await vi.advanceTimersByTimeAsync(1_000);
			expect(connect).toHaveBeenCalledTimes(4);
		} finally {
			stop();
		}
	});
});
