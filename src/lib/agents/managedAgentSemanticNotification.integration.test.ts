// @vitest-environment jsdom

import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	getDockview: vi.fn(),
	isAgentPaneSeen: vi.fn(() => false),
	notifyPrefs: vi.fn(),
	systemNotify: vi.fn(async () => ({ accepted: true })),
	systemWithdraw: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/settings/notify", () => ({
	notifyPrefs: mocks.notifyPrefs,
	systemNotify: mocks.systemNotify,
	systemWithdraw: mocks.systemWithdraw,
}));
vi.mock("@/lib/workspace/layout/agentPaneLocations", async (original) => ({
	...(await original<typeof import("@/lib/workspace/layout/agentPaneLocations")>()),
	isAgentPaneSeen: mocks.isAgentPaneSeen,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/dockRegistry")
	>()),
	getDockview: mocks.getDockview,
	mountedDockviewEntries: () => [],
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	isMainWindow: () => true,
}));

import { installAgentAttentionNotifier } from "@/lib/agents/agentAttentionNotifier";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import { SIGN_OUT_RECOVERY_GRACE_MS } from "@/lib/agents/agentStateModel";
import type {
	ManagedAgentSemanticObserverClient,
	ManagedAgentSemanticObserverConnection,
} from "@/lib/agents/managedAgentSemanticObserverClient";
import { installManagedAgentSemanticObserverRuntime } from "@/lib/agents/managedAgentSemanticObserverRuntime";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { HmuxSessionFailureError } from "@/lib/hmux/failure/sessionFailure";
import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { publishHmuxControlPlaneCensus } from "@/lib/hmux/identity/hmuxControlPlaneCensusFeed";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import type {
	HmuxAgentRuntimeState,
	HmuxControlPlaneCensus,
	HmuxProviderConversationIdentity,
	HmuxSessionSummary,
} from "@/lib/ipc";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionSummaryFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const agent = agentFixture({
	id: "agent-background",
	name: "background",
	projectId: "project-background",
	sessionId: "session-background",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-background",
		workspaceId: "workspace-background",
		stopFence: stopFenceFixture({ terminalEpoch: "terminal-a" }),
	}),
});

const emptyCensus: HmuxControlPlaneCensus = {
	policy: {
		activation: "local_bundled_or_installed_current",
		signedReleaseFetch: "not_implemented",
		signedPackageInstall: "blocked_missing_trust_root",
	},
	sessions: [],
	protectedBuildIds: [],
};

const working: HmuxAgentRuntimeState = {
	terminalEpoch: "terminal-a",
	revision: "1",
	observedThroughOutputSeq: "8",
	lifecycle: "running",
	activity: "working",
	attention: "none",
	source: "controller_input",
	turnCompletedCount: "0",
};

interface FakeConnection extends ManagedAgentSemanticObserverConnection {
	closed: boolean;
	disconnect(): void;
	emit(state: HmuxAgentRuntimeState): void;
	emitIdentity(identity: HmuxProviderConversationIdentity): void;
	forceEmit(state: HmuxAgentRuntimeState): void;
}

function fakeClient(initialState: () => HmuxAgentRuntimeState): {
	client: ManagedAgentSemanticObserverClient;
	connections: FakeConnection[];
} {
	const connections: FakeConnection[] = [];
	const client: ManagedAgentSemanticObserverClient = {
		connect: vi.fn(async (request) => {
			const initial = initialState();
			const connection: FakeConnection = {
				terminalEpoch: initial.terminalEpoch,
				closed: false,
				close: vi.fn(async () => {
					connection.closed = true;
				}),
				disconnect: () => {
					if (!connection.closed) request.onDisconnected();
				},
				emit: (state) => {
					if (!connection.closed) request.onRuntimeState(state);
				},
				emitIdentity: (identity) => {
					if (!connection.closed) request.onConversationIdentity(identity);
				},
				forceEmit: request.onRuntimeState,
			};
			connections.push(connection);
			request.onRuntimeState(initial);
			return connection;
		}),
	};
	return { client, connections };
}

async function flushMicrotasks(): Promise<void> {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

function resetAttentionStore(): void {
	useAgentAttention.setState({
		episodes: {},
		turns: {},
		readMarks: {},
		watchedFinishes: {},
		episodeKinds: {},
		episodeIds: {},
		displayStates: {},
		armedCompletions: {},
		recoveryWaits: {},
		signedOutSwitches: {},
		recoveryUnknown: {},
		switchingAccount: {},
		waitsForLead: {},
	});
}

beforeEach(() => {
	vi.useFakeTimers();
	vi.clearAllMocks();
	mocks.notifyPrefs.mockReturnValue({
		enabled: true,
		approvalRequired: true,
		agentExited: true,
		suppressWhenVisible: false,
	});
	mocks.getDockview.mockReturnValue(undefined);
	mocks.isAgentPaneSeen.mockReturnValue(false);
	useStore.setState({
		agents: [agent],
		projects: [
			{
				id: "project-background",
				name: "Background Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		sshHosts: [],
		agentActivity: { [agent.id]: "working" },
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		hmuxSessionMetadata: {},
	});
	resetAttentionStore();
});

afterEach(() => {
	vi.useRealTimers();
	useStore.setState({
		agents: [],
		projects: [],
		sshHosts: [],
		agentActivity: {},
		sessionAgentRuntimeState: {},
		sessionAgentRuntimeObservers: {},
		hmuxSessionMetadata: {},
	});
	resetAttentionStore();
});

it.each([
	["a finished turn, which alerts nothing by itself (#3124)", { turnCompletedCount: "1" }, null],
	[
		"an approval, which alerts once",
		{ attention: "approval_required", attentionId: "approval-a" },
		"agents.attention.approvalNeeded",
	],
	[
		"a failed turn, which alerts once",
		{ attention: "error", attentionId: "failure-a" },
		"agents.chat.lifecycle.turn_failed",
	],
] as const)("turns one background Host episode, %s, into one episode and its notifications", async (_name, change, bodyKey) => {
	const notifications = bodyKey ? 1 : 0;
	let reconnectSnapshot = working;
	const { client, connections } = fakeClient(() => reconnectSnapshot);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	let stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	onTestFinished(() => {
		stopRuntime();
		stopNotifier();
		stopWatch();
	});
	await flushMicrotasks();

	expect(connections).toHaveLength(1);
	expect(mocks.systemNotify).not.toHaveBeenCalled();
	const completed: HmuxAgentRuntimeState = {
		...working,
		revision: "2",
		observedThroughOutputSeq: "14",
		activity: "waiting",
		source: "provider_event",
		...change,
	};
	connections[0].emit(completed);
	// A failure first asks whether the backend owns this limit notice.
	if ("attention" in change && change.attention === "error") {
		await vi.advanceTimersByTimeAsync(0);
	}

	expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
	expect(mocks.systemNotify).toHaveBeenCalledTimes(notifications);
	if (bodyKey) {
		expect(mocks.systemNotify).toHaveBeenCalledWith(
			"background · Background Project",
			t(bodyKey),
			expect.objectContaining({ eventId: expect.any(String) }),
		);
	}

	// Duplicate reports and a reconnect snapshot carry the same revision/count.
	connections[0].emit(completed);
	reconnectSnapshot = completed;
	connections[0].disconnect();
	await vi.advanceTimersByTimeAsync(1_000);
	await flushMicrotasks();
	expect(connections).toHaveLength(2);
	expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
	expect(mocks.systemNotify).toHaveBeenCalledTimes(notifications);

	// Reinstalling the main-window runtime models a frontend reload. The exact
	// attach snapshot is a baseline, not a second completion episode.
	stopRuntime();
	await flushMicrotasks();
	stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	await flushMicrotasks();
	expect(connections).toHaveLength(3);
	expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
	expect(mocks.systemNotify).toHaveBeenCalledTimes(notifications);
});

/** The Host stopped at its expired sign-in. */
const signedOut: HmuxAgentRuntimeState = {
	...working,
	revision: "2",
	activity: "waiting",
	attention: "input_required",
	attentionId: "sign-in-1",
	startupGate: "login",
	source: "provider_event",
};

it("calls the person for a sign-out only once account recovery cannot move it", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		// The backend's recovery moves a sign-out in this terminal, and its
		// attempt took this one.
		useAgentAttention.getState().setRecoveryFacts({
			waits: {},
			signedOutSwitches: {
				[agent.id]: {
					agentId: agent.id,
					terminalEpoch: "terminal-a",
					movingAttentionId: "sign-in-1",
				},
			},
			unknown: {},
		});
		connections[0].emit(signedOut);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"connecting",
		);
		expect(readNeedsPerson().has(agent.id)).toBe(false);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		expect(mocks.systemNotify).not.toHaveBeenCalled();
		// A move under way takes as long as it takes.
		await vi.advanceTimersByTimeAsync(SIGN_OUT_RECOVERY_GRACE_MS * 2);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"connecting",
		);
		expect(mocks.systemNotify).not.toHaveBeenCalled();

		// Its attempt stopped: no account was usable, or the move failed.
		useAgentAttention.getState().setRecoveryFacts({
			waits: {},
			signedOutSwitches: {
				[agent.id]: {
					agentId: agent.id,
					terminalEpoch: "terminal-a",
					stoppedAttentionId: "sign-in-1",
				},
			},
			unknown: {},
		});
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"signedOut",
		);
		expect(readNeedsPerson().get(agent.id)?.reason).toBe("sign_in");
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
		expect(mocks.systemNotify).toHaveBeenCalledWith(
			"background · Background Project",
			t("agents.status.signedOutGuidance"),
			expect.objectContaining({
				eventId: "hmux:session-background:terminal-a:attention:sign-in-1",
			}),
		);
	} finally {
		stopRuntime();
		stopNotifier();
		stopWatch();
	}
});

/** #976 review: a listing is a promise until recovery's owner takes the
 * episode. One it never takes (the Host could not be inspected, typing was
 * pending in the terminal, or the scan never saw it) calls the person once
 * the grace ends instead of reading connecting for ever. */
it("calls the person once a sign-out recovery promised is not taken within its grace", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		useAgentAttention.getState().setRecoveryFacts({
			waits: {},
			signedOutSwitches: {
				[agent.id]: { agentId: agent.id, terminalEpoch: "terminal-a" },
			},
			unknown: {},
		});
		connections[0].emit(signedOut);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"connecting",
		);
		expect(useAgentAttention.getState().switchingAccount[agent.id]).toBe(true);
		await vi.advanceTimersByTimeAsync(SIGN_OUT_RECOVERY_GRACE_MS - 1);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"connecting",
		);
		expect(mocks.systemNotify).not.toHaveBeenCalled();

		// Nothing else changes: the grace ending alone reads the agent again.
		await vi.advanceTimersByTimeAsync(1);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"signedOut",
		);
		expect(
			useAgentAttention.getState().switchingAccount[agent.id],
		).toBeUndefined();
		expect(readNeedsPerson().get(agent.id)?.reason).toBe("sign_in");
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
	} finally {
		stopRuntime();
		stopNotifier();
		stopWatch();
	}
});

/** #976 review: until this window hears from the agent's backend, whether
 * recovery moves its sign-out is not known. The episode waits for the facts,
 * so a move they show calls nobody, and no move calls the person once. */
it("holds a sign-out's call until the agent's recovery facts are known", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	const unknown = {
		waits: {},
		signedOutSwitches: {},
		unknown: { [agent.id]: true as const },
	};
	try {
		await flushMicrotasks();
		useAgentAttention.getState().setRecoveryFacts(unknown);
		connections[0].emit(signedOut);
		// The display reads the Host; only the episode waits.
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"signedOut",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		expect(mocks.systemNotify).not.toHaveBeenCalled();

		// The backend's first answer: recovery moves it. Nobody was called.
		useAgentAttention.getState().setRecoveryFacts({
			waits: {},
			signedOutSwitches: {
				[agent.id]: {
					agentId: agent.id,
					terminalEpoch: "terminal-a",
					movingAttentionId: "sign-in-1",
				},
			},
			unknown: {},
		});
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"connecting",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		expect(mocks.systemNotify).not.toHaveBeenCalled();

		// Another sign-out while the facts are not known again, then known:
		// no move, so the person is called once.
		connections[0].emit({ ...working, revision: "3" });
		useAgentAttention.getState().setRecoveryFacts(unknown);
		connections[0].emit({
			...signedOut,
			revision: "4",
			attentionId: "sign-in-2",
		});
		expect(mocks.systemNotify).not.toHaveBeenCalled();
		useAgentAttention
			.getState()
			.setRecoveryFacts({ waits: {}, signedOutSwitches: {}, unknown: {} });
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"signedOut",
		);
		expect(readNeedsPerson().get(agent.id)?.reason).toBe("sign_in");
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
	} finally {
		stopRuntime();
		stopNotifier();
		stopWatch();
	}
});

it("calls the person for a sign-out at once when recovery does not move it", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		// Recovery is off, or the pool has no other usable login: the backend
		// lists no move for the Agent.
		connections[0].emit(signedOut);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"signedOut",
		);
		expect(readNeedsPerson().get(agent.id)?.reason).toBe("sign_in");
		expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
	} finally {
		stopRuntime();
		stopNotifier();
		stopWatch();
	}
});

it("withdraws a disconnected working observation until the same Host delivers its current state", async () => {
	let snapshot = working;
	const { client, connections } = fakeClient(() => snapshot);
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"working",
		);
		connections[0].disconnect();
		// The Host fact and completion counter remain available for fencing,
		// but an unavailable observer cannot claim that fact is still current.
		expect(
			useStore.getState().sessionAgentRuntimeState[agent.sessionId],
		).toEqual(working);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		snapshot = {
			...working,
			revision: "2",
			activity: "waiting",
			source: "provider_event",
			turnCompletedCount: "1",
		};
		await vi.advanceTimersByTimeAsync(1_000);
		await flushMicrotasks();
		expect(connections).toHaveLength(2);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"waiting",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

it("does not keep a former working display when the next observation cannot attach", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		vi.mocked(client.connect).mockRejectedValue(
			new Error("hmux_endpoint_unavailable"),
		);
		connections[0].disconnect();
		await vi.advanceTimersByTimeAsync(300_000);
		await flushMicrotasks();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		expect(
			useStore.getState().sessionAgentRuntimeState[agent.sessionId],
		).toEqual(working);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

it("keeps a live pane observation when the background stream fails, rejecting retired callbacks", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	await flushMicrotasks();
	const pane = useStore
		.getState()
		.beginSessionAgentRuntimeObservation(agent.sessionId);
	try {
		pane.publish({ ...working, revision: "2", activity: "waiting" });
		connections[0].disconnect();
		connections[0].forceEmit({ ...working, revision: "99" });
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"waiting",
		);
		expect(
			useStore.getState().sessionAgentRuntimeState[agent.sessionId].revision,
		).toBe("2");
		pane.dispose();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
	} finally {
		pane.dispose();
		stopRuntime();
		stopWatch();
	}
});

it("does not repeat an approval episode across a disconnected observation", async () => {
	let snapshot = working;
	const { client, connections } = fakeClient(() => snapshot);
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	await flushMicrotasks();
	try {
		snapshot = {
			...working,
			revision: "2",
			activity: "waiting",
			attention: "approval_required",
			attentionId: "approval-a",
		};
		connections[0].emit(snapshot);
		expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
		connections[0].disconnect();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		await vi.advanceTimersByTimeAsync(1_000);
		await flushMicrotasks();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"blocked",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBe(1);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

function sessionNotFound(): HmuxStructuredTerminalAttachError {
	return new HmuxStructuredTerminalAttachError({
		code: "hmux_session_not_found",
		message:
			'Hmux session "session-background" was not found in workspace "workspace-background"',
		retryDirective: "never",
	});
}

/** A census source the test answers by hand: each failed attach asks once. */
function censusOnRequest() {
	const listeners: ((sessions: readonly HmuxSessionSummary[]) => void)[] = [];
	return {
		requests: () => listeners.length,
		answer: (sessions: readonly HmuxSessionSummary[]) => {
			for (const listener of listeners.splice(0)) listener(sessions);
		},
		next: (listener: (sessions: readonly HmuxSessionSummary[]) => void) => {
			listeners.push(listener);
			return () => {
				const index = listeners.indexOf(listener);
				if (index >= 0) listeners.splice(index, 1);
			};
		},
	};
}

function exactBinding() {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || !binding.stopFence) {
		throw new Error("expected exact managed fixture binding");
	}
	return { ...binding, stopFence: binding.stopFence };
}

it("records the Host's exit once a census taken after the answer agrees, and stops retrying", async () => {
	// A binding whose session no longer exists in any discovery root can never
	// attach. Live daily driver 2026-08-24: 28 such zombie bindings replayed the
	// full 11-attempt cycle every boot (~300 failed attaches per boot) and made
	// hmux-connection-diagnostics 508/512 one code. The catalog's typed verdict
	// (hmux_session_not_found), confirmed by a census taken after it, must end
	// the observation without another attach. After a reload nothing in this
	// window says the Agent is alive, and its row reads Exited, not unknown.
	useStore.setState({ agentActivity: {} });
	const census = censusOnRequest();
	const connect = vi.fn(async () => {
		throw sessionNotFound();
	});
	const refreshRuntimeProjection = vi.fn();
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		refreshRuntimeProjection,
		census.next,
	);
	try {
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
		expect(refreshRuntimeProjection).toHaveBeenCalledWith({
			agentId: agent.id,
			evidence: expect.stringContaining("semantic_source_retired"),
			origin: "hmux",
		});
		// Until the census answers, the answer alone proves nothing.
		expect(census.requests()).toBe(1);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		// It waits for the census instead of spending attaches.
		await vi.advanceTimersByTimeAsync(120_000);
		expect(connect).toHaveBeenCalledTimes(1);

		census.answer([]);
		expect(useStore.getState().agentActivity[agent.id]).toBe("exited");
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"exited",
		);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		await vi.advanceTimersByTimeAsync(120_000);
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

it("never records a live agent Exited from a census older than its first attach", async () => {
	// Started by another client (a CLI run, a lead's worker): this window
	// recorded no spawn, and its last census predates the session. The first
	// attach races the session's publication.
	useStore.setState({ agentActivity: {} });
	publishHmuxControlPlaneCensus(
		{ ...emptyCensus, sessions: [] },
		Date.now() - 60_000,
	);
	const { client } = fakeClient(() => working);
	const connect = vi.fn(client.connect).mockRejectedValueOnce(sessionNotFound());
	const exited = vi.fn();
	const stopWatch = installAgentAttentionWatch();
	const stopExitedWatch = useStore.subscribe((state) => {
		if (state.agentActivity[agent.id] === "exited") exited();
	});
	const stopRuntime = installManagedAgentSemanticObserverRuntime({ connect });
	try {
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
		expect(exited).not.toHaveBeenCalled();
		// The census requested after the answer lists the session live.
		const binding = exactBinding();
		publishHmuxControlPlaneCensus({
			...emptyCensus,
			sessions: [
				hmuxSessionSummaryFixture({
					sessionId: binding.sessionId,
					workspaceId: binding.workspaceId,
					terminalEpoch: binding.stopFence.terminalEpoch,
					stopFence: binding.stopFence,
				}),
			],
		});
		await vi.advanceTimersByTimeAsync(1_000);
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(2);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"working",
		);
		expect(exited).not.toHaveBeenCalled();
	} finally {
		stopRuntime();
		stopExitedWatch();
		stopWatch();
	}
});

it("stops without recording an exit for a binding with no published generation", async () => {
	const { stopFence: _, ...unfenced } = exactBinding();
	useStore.setState({
		agentActivity: {},
		agents: [{ ...agent, runtimeBinding: unfenced }],
	});
	const census = censusOnRequest();
	const connect = vi.fn(async () => {
		throw sessionNotFound();
	});
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		undefined,
		census.next,
	);
	try {
		await vi.advanceTimersByTimeAsync(120_000);
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
		expect(census.requests()).toBe(0);
		expect(useStore.getState().agentActivity[agent.id]).toBeUndefined();
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

it("retries a first attach that raced publication of a spawn this window recorded", async () => {
	useStore.setState({ agentActivity: { [agent.id]: "connecting" } });
	const census = censusOnRequest();
	const { client } = fakeClient(() => working);
	const connect = vi.fn(client.connect).mockRejectedValueOnce(sessionNotFound());
	const stopWatch = installAgentAttentionWatch();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		undefined,
		census.next,
	);
	try {
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
		expect(census.requests()).toBe(0);
		expect(useStore.getState().agentActivity[agent.id]).toBe("connecting");
		await vi.advanceTimersByTimeAsync(1_000);
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(2);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"working",
		);
	} finally {
		stopRuntime();
		stopWatch();
	}
});

it("retries within its budget while each later census lists the session", async () => {
	useStore.setState({ agentActivity: {} });
	const binding = exactBinding();
	const listed = hmuxSessionSummaryFixture({
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
		terminalEpoch: binding.stopFence.terminalEpoch,
		stopFence: binding.stopFence,
	});
	const connect = vi.fn(async () => {
		throw sessionNotFound();
	});
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		undefined,
		(listener) => {
			listener([listed]);
			return () => undefined;
		},
	);
	try {
		await vi.advanceTimersByTimeAsync(300_000);
		await flushMicrotasks();
		expect(useStore.getState().agentActivity[agent.id]).toBeUndefined();
		expect(connect).toHaveBeenCalledTimes(11);
	} finally {
		stopRuntime();
	}
});

it("reads an unobserved Host-bound agent as unknown, never the unobserved default", () => {
	const legacy = agentFixture({ id: "agent-legacy", sessionId: "session-legacy" });
	useStore.setState({ agents: [agent, legacy], agentActivity: {} });
	const stopWatch = installAgentAttentionWatch();
	try {
		// No observer here and no Host state: a managed agent proves nothing.
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"unknown",
		);
		// An agent with no Host binding keeps the legacy default.
		expect(useAgentAttention.getState().displayStates[legacy.id]).toBe(
			"exited",
		);
		// An exit the Host reported still reads Exited.
		useStore.getState().setAgentActivity(agent.id, "exited");
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe(
			"exited",
		);
	} finally {
		stopWatch();
	}
});

it("uses the typed retry directive as the observer retry authority", async () => {
	const neverConnect = vi.fn(async () => {
		throw new HmuxStructuredTerminalAttachError({
			code: "hmux_backend_state_conflict",
			message: "opaque terminal attach refusal",
			retryDirective: "never",
		});
	});
	const stopNever = installManagedAgentSemanticObserverRuntime({
		connect: neverConnect,
	});
	await flushMicrotasks();
	await vi.advanceTimersByTimeAsync(120_000);
	await flushMicrotasks();
	expect(neverConnect).toHaveBeenCalledTimes(1);
	stopNever();

	const resyncConnect = vi.fn(async () => {
		throw new HmuxStructuredTerminalAttachError({
			code: "hmux_descriptor_unavailable",
			message: "opaque terminal attach refusal",
			retryDirective: "retry_after_resync",
		});
	});
	const refreshRuntimeProjection = vi.fn();
	const stopResync = installManagedAgentSemanticObserverRuntime(
		{ connect: resyncConnect },
		refreshRuntimeProjection,
	);
	await flushMicrotasks();
	expect(refreshRuntimeProjection).toHaveBeenCalledWith({
		agentId: agent.id,
		evidence: expect.stringContaining("semantic_attach_resync_requested"),
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(1_000);
	await flushMicrotasks();
	expect(resyncConnect).toHaveBeenCalledTimes(2);
	stopResync();
});

it("retires an unavailable observer when census proves its exact generation exited", async () => {
	const connect = vi.fn(async () => {
		throw new Error("hmux_endpoint_unavailable");
	});
	const stopRuntime = installManagedAgentSemanticObserverRuntime({ connect });
	await flushMicrotasks();

	expect(connect).toHaveBeenCalledTimes(1);
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || !binding.stopFence) {
		throw new Error("expected exact managed fixture binding");
	}
	const exited = hmuxSessionSummaryFixture({
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
		lifecycle: "exited",
		manifestLifecycle: "exited",
		health: "exited",
		hostProcessAlive: false,
		terminalEpoch: binding.stopFence.terminalEpoch,
		stopFence: binding.stopFence,
	});
	useStore.setState({
		hmuxSessionMetadata: {
			[hmuxSessionMetadataKey(exited.workspaceId, exited.sessionId)]: exited,
		},
	});
	await flushMicrotasks();
	await vi.advanceTimersByTimeAsync(120_000);
	await flushMicrotasks();

	expect(connect).toHaveBeenCalledTimes(1);
	stopRuntime();
});

/** An Agent on an SSH backend, made the only Agent in the store. */
function storeRemoteAgent() {
	const remoteAgent = agentFixture({
		id: "agent-remote",
		projectId: "project-remote",
		sessionId: "session-remote",
		sessionKind: "ssh",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "ssh-profile",
			sessionId: "session-remote",
			workspaceId: "workspace-remote",
			createIdempotencyKey: "create-remote",
			commandBridgeNonce: "bridge-remote",
			backendProfileId: "ssh-profile",
			stopFence: stopFenceFixture(),
		},
	});
	useStore.setState({
		agents: [remoteAgent],
		projects: [
			{
				id: "project-remote",
				name: "Remote Project",
				path: "/repo",
				kind: "ssh",
				sshHostId: "ssh-profile",
				isRepo: true,
			},
		],
		sshHosts: [
			{
				id: "ssh-profile",
				name: "Remote",
				host: "backend.example.test",
				port: 22,
				user: "dure",
				auth: "auto",
			},
		],
	});
	return remoteAgent;
}

it("reconciles an SSH source whose managed generation was replaced", async () => {
	const remoteAgent = storeRemoteAgent();
	const connect = vi.fn(async (request) => {
		expect(request.binding.source).toBe("ssh");
		throw new Error("remote_hmux_managed_attach_generation_changed");
	});
	const refreshRuntimeProjection = vi.fn();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		refreshRuntimeProjection,
	);
	await flushMicrotasks();

	expect(connect).toHaveBeenCalledTimes(1);
	expect(refreshRuntimeProjection).toHaveBeenCalledWith({
		agentId: remoteAgent.id,
		evidence: expect.stringContaining("semantic_source_retired"),
		origin: "hmux",
	});
	await vi.advanceTimersByTimeAsync(120_000);
	await flushMicrotasks();
	expect(connect).toHaveBeenCalledTimes(1);
	// A replaced generation is not this Agent's exit.
	expect(useStore.getState().agentActivity[remoteAgent.id]).toBeUndefined();

	stopRuntime();
});

it("records an SSH agent's exit from its remote Host's own catalog answer", async () => {
	const remoteAgent = storeRemoteAgent();
	const census = censusOnRequest();
	const connect = vi.fn(async () => {
		throw new Error("remote_hmux_session_not_found");
	});
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		{ connect },
		undefined,
		census.next,
	);
	try {
		await flushMicrotasks();
		expect(connect).toHaveBeenCalledTimes(1);
		// The remote catalog is that Host's census; the local one says nothing.
		expect(census.requests()).toBe(0);
		expect(useStore.getState().agentActivity[remoteAgent.id]).toBe("exited");
		await vi.advanceTimersByTimeAsync(120_000);
		expect(connect).toHaveBeenCalledTimes(1);
	} finally {
		stopRuntime();
	}
});

it("publishes an exited native generation as a projection refresh hint", async () => {
	const { client, connections } = fakeClient(() => working);
	const refreshRuntimeProjection = vi.fn();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(
		client,
		refreshRuntimeProjection,
	);
	await flushMicrotasks();

	connections[0].emit({
		...working,
		revision: "2",
		observedThroughOutputSeq: "12",
		lifecycle: "exited",
		source: "process_lifecycle",
	});

	expect(refreshRuntimeProjection).toHaveBeenCalledWith({
		agentId: agent.id,
		evidence: expect.stringContaining("semantic_runtime_exited"),
		origin: "hmux",
	});
	stopRuntime();
});

it("does not retry semantic attachment after the runtime reports a terminal failure", async () => {
	const connect = vi.fn(async () => {
		throw new HmuxSessionFailureError({
			correlationId: "failure_0123456789abcdef",
			sessionId: "session-background",
			workspaceId: "workspace-background",
			terminalEpoch: "terminal-a",
			code: "provider_exited_before_conversation_identity",
			phase: "conversation_identity",
			summary:
				"Managed provider exited before conversation identity was established.",
			exitKind: "provider_error",
			exitCode: 1,
			occurredUnixMs: "3000",
			retryPosture: "never",
		});
	});
	const stopRuntime = installManagedAgentSemanticObserverRuntime({ connect });
	await flushMicrotasks();

	expect(connect).toHaveBeenCalledTimes(1);
	await vi.advanceTimersByTimeAsync(120_000);
	await flushMicrotasks();
	expect(connect).toHaveBeenCalledTimes(1);

	stopRuntime();
});

it("rejects reports from a replaced binding and from the wrong terminal epoch", async () => {
	let initial = working;
	const { client, connections } = fakeClient(() => initial);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	await flushMicrotasks();

	const successorBinding = managedBindingFixture({
		sessionId: "session-successor",
		workspaceId: "workspace-background",
		createIdempotencyKey: "create-successor",
		stopFence: stopFenceFixture({ terminalEpoch: "terminal-b" }),
	});
	initial = {
		...working,
		terminalEpoch: "terminal-b",
		revision: "1",
		observedThroughOutputSeq: "0",
		activity: "waiting",
		source: "provider_event",
	};
	useStore.setState((state) => ({
		agents: state.agents.map((candidate) =>
			candidate.id === agent.id
				? {
						...candidate,
						sessionId: "session-successor",
						runtimeBinding: successorBinding,
					}
				: candidate,
		),
	}));
	await flushMicrotasks();

	expect(connections).toHaveLength(2);
	expect(connections[0].closed).toBe(true);
	const staleCompletion: HmuxAgentRuntimeState = {
		...working,
		revision: "99",
		activity: "waiting",
		source: "provider_event",
		turnCompletedCount: "99",
	};
	connections[0].forceEmit(staleCompletion);
	connections[1].forceEmit(staleCompletion);

	expect(
		useStore.getState().sessionAgentRuntimeState["session-successor"],
	).toEqual(initial);
	expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
	expect(mocks.systemNotify).not.toHaveBeenCalled();

	stopRuntime();
	stopNotifier();
	stopWatch();
});

it("restores the live Host conversation identity if a store rehydration drops it for the same generation (#3459)", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	try {
		await flushMicrotasks();
		expect(connections).toHaveLength(1);
		const rev2: HmuxProviderConversationIdentity = {
			sessionId: "session-background",
			workspaceId: "workspace-background",
			...stopFenceFixture({ terminalEpoch: "terminal-a" }),
			revision: "2",
			observedThroughOutputSeq: "12",
			providerId: "codex",
			conversationId: "conv-resumed",
			source: "provider_event",
		};
		connections[0].emitIdentity(rev2);
		const initialBinding = useStore.getState().agents[0]?.runtimeBinding;
		expect(
			initialBinding?.runtime === "hmux_managed_v1"
				? initialBinding.conversationIdentity
				: undefined,
		).toEqual({ schemaVersion: 1, ...rev2 });

		// Simulate a rehydration from stale storage written before the observer's
		// conversation identity committed: same session & stopFence, identity missing.
		useStore.setState({
			agents: [
				agentFixture({
					...agent,
					conversationId: "conv-resumed",
					conversationIdentity: undefined,
					runtimeBinding: managedBindingFixture({
						sessionId: "session-background",
						workspaceId: "workspace-background",
						stopFence: stopFenceFixture({ terminalEpoch: "terminal-a" }),
					}),
				}),
			],
		});

		expect(connections).toHaveLength(1);
		const restoredBinding = useStore.getState().agents[0]?.runtimeBinding;
		expect(restoredBinding?.runtime).toBe("hmux_managed_v1");
		if (restoredBinding?.runtime === "hmux_managed_v1") {
			expect(restoredBinding.conversationIdentity).toEqual({
				schemaVersion: 1,
				...rev2,
			});
		}
		expect(useStore.getState().agents[0]?.conversationIdentity).toEqual({
			state: "ready",
			conversationId: "conv-resumed",
		});

		// Moving to a new generation retires the old observer and never carries its identity.
		useStore.setState({
			agents: [
				agentFixture({
					...agent,
					sessionId: "session-successor",
					conversationId: "conv-resumed",
					conversationIdentity: undefined,
					runtimeBinding: managedBindingFixture({
						sessionId: "session-successor",
						workspaceId: "workspace-background",
						stopFence: stopFenceFixture({ terminalEpoch: "terminal-b" }),
					}),
				}),
			],
		});
		const successorBinding = useStore.getState().agents[0]?.runtimeBinding;
		expect(successorBinding?.runtime).toBe("hmux_managed_v1");
		if (successorBinding?.runtime === "hmux_managed_v1") {
			expect(successorBinding.conversationIdentity).toBeUndefined();
		}
	} finally {
		stopRuntime();
	}
});

it("tells the person once, only when a worker's lead left its request open for a minute (#4149)", async () => {
	const worker = { ...agent, runParent: { agentId: "agent-lead" } };
	const lead = agentFixture({ id: "agent-lead", name: "lead", projectId: agent.projectId, sessionId: "session-lead" });
	useStore.setState({
		agents: [lead, worker],
		agentActivity: { [agent.id]: "working", [lead.id]: "working" },
	});
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	onTestFinished(() => {
		stopRuntime();
		stopNotifier();
		stopWatch();
	});
	await flushMicrotasks();
	let revision = 1;
	const tell = (change: Partial<HmuxAgentRuntimeState>) => {
		revision += 1;
		connections[0].emit({
			...working,
			revision: String(revision),
			observedThroughOutputSeq: String(revision + 10),
			source: "provider_event",
			...change,
		});
	};
	const ask = (attentionId: string) =>
		tell({
			activity: "waiting",
			attention: "approval_required",
			attentionId,
			attentionSinceUnixMs: Date.now(),
		});
	const quiet = () => {
		expect(readNeedsPerson().size).toBe(0);
		expect(useAgentAttention.getState().episodes[agent.id]).toBeUndefined();
		expect(mocks.systemNotify).not.toHaveBeenCalled();
	};

	for (let turn = 0; turn < 10; turn += 1) {
		ask(`approval-${turn}`);
		expect(useAgentAttention.getState().displayStates[agent.id]).toBe("blocked");
		quiet();
		await vi.advanceTimersByTimeAsync(2_000);
		quiet();
		tell({});
		quiet();
	}

	ask("approval-left");
	const beganAtMs = Date.now();
	await vi.advanceTimersByTimeAsync(59_999);
	quiet();
	await vi.advanceTimersByTimeAsync(1);
	expect([...readNeedsPerson()]).toEqual([[agent.id, { reason: "approval", sinceMs: beganAtMs }]]);
	expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
	await vi.advanceTimersByTimeAsync(120_000);
	expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
});

it("withdraws an agent's desktop alert once its approval settles, and keeps it while disconnected (#5689)", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	onTestFinished(() => {
		stopRuntime();
		stopNotifier();
		stopWatch();
	});
	await flushMicrotasks();

	connections[0].emit({
		...working,
		revision: "2",
		observedThroughOutputSeq: "12",
		activity: "waiting",
		attention: "approval_required",
		attentionId: "approval-1",
		source: "provider_event",
	});
	await flushMicrotasks();
	expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
	const eventId = `hmux:${agent.sessionId}:${working.terminalEpoch}:attention:approval-1`;
	expect(mocks.systemNotify).toHaveBeenLastCalledWith(
		expect.any(String),
		expect.any(String),
		expect.objectContaining({ eventId }),
	);
	expect(mocks.systemWithdraw).not.toHaveBeenCalled();

	// Disconnecting leaves state unknown: the alert stays.
	connections[0].close();
	await flushMicrotasks();
	expect(useAgentAttention.getState().displayStates[agent.id]).toBe("unknown");
	expect(mocks.systemWithdraw).not.toHaveBeenCalled();

	// Reconnecting with the approval answered withdraws the exact alert.
	await vi.advanceTimersByTimeAsync(5_000);
	await flushMicrotasks();
	connections[connections.length - 1].emit({
		...working,
		revision: "3",
		observedThroughOutputSeq: "13",
		activity: "working",
		attention: "none",
		source: "provider_event",
	});
	await flushMicrotasks();
	expect(mocks.systemWithdraw).toHaveBeenCalledTimes(1);
	expect(mocks.systemWithdraw).toHaveBeenCalledWith([eventId]);
});

it("keeps a failed turn's alert while the agent rests after failure, and withdraws it once resumed (#5689)", async () => {
	const { client, connections } = fakeClient(() => working);
	const stopWatch = installAgentAttentionWatch();
	const stopNotifier = installAgentAttentionNotifier();
	const stopRuntime = installManagedAgentSemanticObserverRuntime(client);
	onTestFinished(() => {
		stopRuntime();
		stopNotifier();
		stopWatch();
	});
	await flushMicrotasks();

	connections[0].emit({
		...working,
		revision: "2",
		observedThroughOutputSeq: "12",
		activity: "waiting",
		attention: "error",
		attentionId: "err-1",
		source: "provider_event",
	});
	await flushMicrotasks();
	const eventId = `hmux:${agent.sessionId}:${working.terminalEpoch}:attention:err-1`;
	expect(mocks.systemNotify).toHaveBeenCalledTimes(1);

	// Real order: Host streams lifecycle "exited" BEFORE async readRestingAgents
	// records restingSince/restingAfterFailure. The failure alert must stay
	// across the brief "exited" flash and after restingAfterFailure lands.
	connections[0].emit({
		...working,
		revision: "3",
		observedThroughOutputSeq: "13",
		lifecycle: "exited",
		activity: "waiting",
		attention: "none",
		source: "process_lifecycle",
	});
	await flushMicrotasks();
	expect(mocks.systemWithdraw).not.toHaveBeenCalled();

	useAgentAttention.setState({
		restingSince: { [agent.id]: Date.now() },
		restingAfterFailure: { [agent.id]: true },
	});
	await flushMicrotasks();
	expect(mocks.systemWithdraw).not.toHaveBeenCalled();

	// Resuming clears restingAfterFailure and starts working: the failure alert withdraws.
	useAgentAttention.setState({
		restingSince: {},
		restingAfterFailure: {},
	});
	connections[0].emit({
		...working,
		revision: "4",
		observedThroughOutputSeq: "14",
		lifecycle: "running",
		activity: "working",
		attention: "none",
		source: "provider_event",
	});
	await flushMicrotasks();
	expect(mocks.systemWithdraw).toHaveBeenCalledTimes(1);
	expect(mocks.systemWithdraw).toHaveBeenCalledWith([eventId]);
});
