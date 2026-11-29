// @vitest-environment jsdom

import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	inspectSessionsExact: vi.fn(),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getAllWebviewWindows: () => Promise.resolve([]),
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/ipc", async (importOriginal) => {
	const original = await importOriginal<typeof import("@/lib/ipc")>();
	return {
		...original,
		hmux: { ...original.hmux, inspectSessionsExact: mocks.inspectSessionsExact },
	};
});
vi.mock("@/lib/workspace/window/windows", () => ({
	isMainWindow: () => true,
}));

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import type {
	ManagedAgentSemanticObserverClient,
	ManagedAgentSemanticObserverConnection,
} from "@/lib/agents/managedAgentSemanticObserverClient";
import { installManagedAgentSemanticObserverRuntime } from "@/lib/agents/managedAgentSemanticObserverRuntime";
import type {
	HmuxAgentRuntimeState,
	HmuxExactSessionInspectionResult,
} from "@/lib/ipc";
import {
	MANAGED_OBSERVATION_FRESHNESS_MS,
	observeManagedControlPlane,
	resetManagedControlPlaneObservationForTest,
} from "@/lib/sessions/managed/managedControlPlaneObservation";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionSummaryFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const stopFence = stopFenceFixture({ terminalEpoch: "terminal-a" });
const agent = agentFixture({
	id: "agent-live",
	sessionId: "session-live",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-live",
		workspaceId: "workspace-live",
		stopFence,
	}),
});
const session = hmuxSessionSummaryFixture({
	sessionId: "session-live",
	workspaceId: "workspace-live",
	terminalEpoch: "terminal-a",
	stopFence,
});

const working: HmuxAgentRuntimeState = {
	terminalEpoch: "terminal-a",
	revision: "1",
	observedThroughOutputSeq: "8",
	lifecycle: "running",
	activity: "working",
	attention: "none",
	source: "provider_event",
	turnCompletedCount: "0",
};
const waiting: HmuxAgentRuntimeState = {
	...working,
	revision: "2",
	observedThroughOutputSeq: "20",
	activity: "waiting",
	turnCompletedCount: "1",
};

const found = (
	agentRuntimeState: HmuxAgentRuntimeState,
): HmuxExactSessionInspectionResult => ({
	outcome: "found",
	session,
	agentRuntimeState,
});
const notFound: HmuxExactSessionInspectionResult = {
	outcome: "not_found",
	sessionId: "session-live",
	workspaceId: "workspace-live",
};

/** A semantic stream that delivers once, then times out on every reconnect,
 * as an attach does under load. */
function reconnectingClient(): {
	client: ManagedAgentSemanticObserverClient;
	disconnect(): void;
} {
	let disconnect: () => void = () => undefined;
	let attempts = 0;
	const client: ManagedAgentSemanticObserverClient = {
		connect: vi.fn(async (request) => {
			attempts += 1;
			if (attempts > 1) {
				throw new Error("structured terminal initial delivery timed out");
			}
			const connection: ManagedAgentSemanticObserverConnection = {
				terminalEpoch: working.terminalEpoch,
				close: vi.fn(async () => undefined),
			};
			disconnect = request.onDisconnected;
			request.onRuntimeState(working);
			return connection;
		}),
	};
	return { client, disconnect: () => disconnect() };
}

async function flushMicrotasks(): Promise<void> {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

const displayed = () => useAgentAttention.getState().displayStates[agent.id];

function resetStores(agents: (typeof agent)[]): void {
	useStore.setState({
		agents,
		layouts: {},
		sshHosts: [],
		agentActivity: {},
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		hmuxSessionMetadata: {},
	});
	useAgentAttention.setState({ displayStates: {}, armedCompletions: {} });
}

let stops: (() => void)[] = [];

/** The main window's stream owner and the attention watch, with the stream
 * already reconnecting: the observation it held is withdrawn. */
async function reconnectingAgent(): Promise<void> {
	const { client, disconnect } = reconnectingClient();
	stops = [
		installAgentAttentionWatch(),
		installManagedAgentSemanticObserverRuntime(client),
	];
	await flushMicrotasks();
	expect(displayed()).toBe("working");
	disconnect();
	expect(displayed()).toBe("unknown");
}

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date("2026-11-29T00:00:00Z"));
	Object.defineProperty(document, "visibilityState", {
		configurable: true,
		value: "visible",
	});
	mocks.inspectSessionsExact.mockReset();
	resetManagedControlPlaneObservationForTest();
	resetStores([agent]);
});

afterEach(() => {
	for (const stop of stops) stop();
	stops = [];
	resetManagedControlPlaneObservationForTest();
	vi.useRealTimers();
	resetStores([]);
});

it("shows a live Agent's Host state from the exact inspection while its stream reconnects", async () => {
	await reconnectingAgent();

	mocks.inspectSessionsExact.mockResolvedValue([found(working)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });
	expect(displayed()).toBe("working");

	// Each pass carries the Host's current state, so the row keeps up.
	mocks.inspectSessionsExact.mockResolvedValue([found(waiting)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });
	expect(displayed()).toBe("waiting");
});

it("stops vouching once a pass no longer finds the session", async () => {
	await reconnectingAgent();
	mocks.inspectSessionsExact.mockResolvedValue([found(working)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });
	expect(displayed()).toBe("working");

	mocks.inspectSessionsExact.mockResolvedValue([notFound]);
	await observeManagedControlPlane({ maxAgeMs: 0 });
	expect(displayed()).toBe("unknown");
});

it("stops vouching when passes stop arriving", async () => {
	await reconnectingAgent();
	mocks.inspectSessionsExact.mockResolvedValue([found(working)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });

	await vi.advanceTimersByTimeAsync(MANAGED_OBSERVATION_FRESHNESS_MS - 1);
	expect(displayed()).toBe("working");
	await vi.advanceTimersByTimeAsync(1);
	expect(displayed()).toBe("unknown");
});

it("keeps vouching through a pass that failed, which proves nothing", async () => {
	await reconnectingAgent();
	mocks.inspectSessionsExact.mockResolvedValue([found(working)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });

	const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
	mocks.inspectSessionsExact.mockRejectedValue(new Error("hmux_unavailable"));
	await observeManagedControlPlane({ maxAgeMs: 0 });
	warn.mockRestore();
	expect(displayed()).toBe("working");
});

it("does not vouch for another generation's state as the Agent's", async () => {
	await reconnectingAgent();
	const successor = { ...working, terminalEpoch: "terminal-b", revision: "9" };
	mocks.inspectSessionsExact.mockResolvedValue([found(successor)]);
	await observeManagedControlPlane({ maxAgeMs: 0 });
	expect(displayed()).toBe("unknown");
});
