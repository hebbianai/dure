// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	getFrameBudgetScheduler,
	resetFrameBudgetSchedulerForTest,
} from "@/lib/scheduling/frameBudgetScheduler";
import { installAutomaticManagedRebootRecoveryService } from "@/lib/sessions/managed/automaticManagedRebootRecoveryService";
import { MANAGED_AGENT_REHOSTED_EVENT } from "@/lib/sessions/managed/managedAgentRehostSynchronization";
import { resetManagedControlPlaneObservationForTest } from "@/lib/sessions/managed/managedControlPlaneObservation";
import {
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
	hmuxPaneRecoveryReports,
	publishHmuxPaneHealthObservation,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { emitCallsFor } from "@/test/emitCalls";

const EARLIER_LOSSES_KEY = "agent-ide-earlier-host-losses";

const mocks = vi.hoisted(() => ({
	emit: vi.fn(),
	inspectSessionsExact: vi.fn(),
	inspectDisconnectedRecovery: vi.fn(),
	executeUnavailableRecovery: vi.fn(),
	reconcileRehost: vi.fn(),
	mountedEntries: vi.fn(),
	worktree: vi.fn(),
	rehostPayload: vi.fn(),
	synchronizeRehost: vi.fn(),
	synchronizeReconciledRehost: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({ emit: mocks.emit }));
vi.mock("@/lib/workspace/dock/dockRegistry", async (original) => ({
	...(await original<typeof import("@/lib/workspace/dock/dockRegistry")>()),
	mountedDockviewEntries: mocks.mountedEntries,
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getAllWebviewWindows: () =>
		Promise.resolve([
			{
				label: "main",
				isVisible: () => Promise.resolve(true),
				isMinimized: () => Promise.resolve(false),
			},
		]),
}));

vi.mock("@/lib/workspace/desktop/desktopVisibilityLease", () => ({
	isDesktopWorkspaceWindowLabel: () => true,
	syncDesktopVisibilityLeasesFromNative: () => Promise.resolve(),
	assessDesktopVisibilityLeases: () => ({
		complete: true,
		visibleDesktopIds: new Set<string>(["desktop-1"]),
	}),
}));

vi.mock("@/lib/ipc", () => ({
	hmux: { inspectSessionsExact: mocks.inspectSessionsExact },
}));

vi.mock("@/lib/sessions/managed/agentWorktreeInspection", () => ({
	inspectAgentWorktree: mocks.worktree,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehost", () => ({
	executeUnavailableManagedAgentRecovery: mocks.executeUnavailableRecovery,
	inspectDisconnectedManagedAgentRecovery: mocks.inspectDisconnectedRecovery,
	managedAgentRehostSyncPayload: mocks.rehostPayload,
	reconcileManagedAgentRehost: mocks.reconcileRehost,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehostSynchronization", () => ({
	MANAGED_AGENT_REHOSTED_EVENT: "agent:managed-rehosted:v2",
	commitManagedAgentRehostReceipt: mocks.synchronizeRehost,
	commitReconciledManagedAgentRehostReceipt: mocks.synchronizeReconciledRehost,
}));

const sourceFence = stopFenceFixture({
	runnerPrincipal: "local-user",
	runnerInstance: "runner-before-reboot",
	hostInstanceId: "host-before-reboot",
	terminalEpoch: "terminal-before-reboot",
});
const replacementFence = stopFenceFixture({
	runnerPrincipal: "local-user",
	runnerInstance: "runner-after-reboot",
	hostInstanceId: "host-after-reboot",
	terminalEpoch: "terminal-after-reboot",
});

function sourceAgent() {
	return managedAgentFixture({
		id: "agent-reboot",
		name: "reboot-pane",
		projectId: "project-1",
		worktreePath: "/repo/.worktrees/reboot-pane",
		branch: "agent/reboot-pane",
		sessionId: "session-before-reboot",
		conversationId: "conversation-exact",
		started: undefined,
		runtimeBinding: managedBindingFixture({
			sessionId: "session-before-reboot",
			workspaceId: "workspace-1",
			createIdempotencyKey: "create-before-reboot",
			stopFence: sourceFence,
		}),
	});
}

function staleSourceSession() {
	return {
		sessionId: "session-before-reboot",
		workspaceId: "workspace-1",
		sessionClass: "managed" as const,
		lifecycle: "unavailable" as const,
		manifestLifecycle: "ready" as const,
		health: "stale_transport" as const,
		hostProcessAlive: false,
		inputAllowed: false,
		detachOnly: true,
		terminalEpoch: sourceFence.terminalEpoch,
		stopFence: sourceFence,
		outputSeq: "42",
		capabilities: [],
	};
}

function replacementSession() {
	return {
		...staleSourceSession(),
		sessionId: "session-after-reboot",
		lifecycle: "ready" as const,
		manifestLifecycle: "ready" as const,
		health: "current_healthy" as const,
		inputAllowed: true,
		detachOnly: false,
		terminalEpoch: replacementFence.terminalEpoch,
		stopFence: replacementFence,
		outputSeq: "0",
	};
}

beforeEach(() => {
	// This app has restored Agents by itself before, and knew of no loss.
	localStorage.setItem(EARLIER_LOSSES_KEY, "");
	vi.useFakeTimers();
	resetFrameBudgetSchedulerForTest();
	vi.setSystemTime(new Date("2026-08-30T01:00:00Z"));
	resetManagedControlPlaneObservationForTest();
	Object.defineProperty(document, "visibilityState", {
		configurable: true,
		value: "visible",
	});
	const agent = sourceAgent();
	const replacement = replacementSession();
	mocks.inspectSessionsExact.mockResolvedValue([
		{ outcome: "found", session: staleSourceSession() },
	]);
	mocks.reconcileRehost.mockResolvedValue(null);
	mocks.mountedEntries.mockReturnValue([]);
	mocks.worktree.mockResolvedValue("present");
	mocks.inspectDisconnectedRecovery.mockImplementation(async () => ({
		agentId: agent.id,
		agentName: agent.name,
		projectId: agent.projectId,
		providerId: agent.provider,
		sourceBinding: agent.runtimeBinding,
		sourceConversationId: agent.conversationId,
		sourceLifecycle: "unavailable",
		sourcePaneState: "absent",
		conversationId: agent.conversationId,
		cwd: agent.worktreePath,
		desktopId: "desktop-1",
		panelId: "agent:agent-reboot",
		permissionMode: "bypass_approvals",
		terminalEnvironment: {},
		plan: { allowed: true },
	}));
	mocks.executeUnavailableRecovery.mockResolvedValue({
		recovery: { replacement },
	});
	mocks.rehostPayload.mockReturnValue({ schemaVersion: 2 });
	mocks.synchronizeRehost.mockImplementation(async () => {
		useStore.setState((state) => ({
			agents: state.agents.map((candidate) =>
				candidate.id === agent.id
					? {
							...candidate,
							sessionId: replacement.sessionId,
							runtimeBinding: {
								...candidate.runtimeBinding!,
								sessionId: replacement.sessionId,
								stopFence: replacementFence,
							},
						}
					: candidate,
			),
		}));
		return { payload: { schemaVersion: 2 } };
	});
	clearHmuxPaneHealth("desktop-1:agent:agent-reboot");
	useStore.setState({
		projects: [
			{
				id: "project-1",
				name: "Repo",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		agents: [agent],
		spaces: [{ id: "desktop-1", name: "Desktop" }],
		activeSpaceId: "desktop-1",
		layouts: {
			"desktop-1": {
				panels: {
					"agent:agent-reboot": {
						contentComponent: "agent",
						params: {},
					},
				},
			},
		},
		hmuxSessionMetadata: {},
		sessionAgentRuntimeState: {},
		agentActivity: {},
		sshHosts: [],
	});
});

afterEach(() => {
	vi.clearAllMocks();
	resetFrameBudgetSchedulerForTest();
	vi.useRealTimers();
});

/** The reconciled restore as it is committed: it looks for no pane (#4090). */
function withoutPane<T extends { payload: object }>(reconciliation: T) {
	return {
		...reconciliation,
		payload: { ...reconciliation.payload, sourcePaneState: "absent" },
	};
}

/** What the pane says while its replacement session is being made. */
function observeHealthDuringRecovery(healthId: string) {
	let observed: ReturnType<typeof getHmuxPaneHealth>;
	const { getMockImplementation } = mocks.executeUnavailableRecovery;
	const replace = getMockImplementation.call(mocks.executeUnavailableRecovery);
	mocks.executeUnavailableRecovery.mockImplementationOnce(
		async (...args: unknown[]) => {
			observed = getHmuxPaneHealth(healthId);
			return replace?.(...args);
		},
	);
	return () => observed;
}

describe("automatic managed reboot recovery service", () => {
	it("coalesces focus, visibility and store wakes behind foreground admission", async () => {
		mocks.inspectSessionsExact.mockResolvedValue([
			{
				outcome: "found",
				session: {
					...staleSourceSession(),
					lifecycle: "ready",
					health: "current_healthy",
				},
			},
		]);
		const scheduler = getFrameBudgetScheduler();
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			scheduler.notifyInteraction("desktop-switch-start");
			window.dispatchEvent(new Event("focus"));
			document.dispatchEvent(new Event("visibilitychange"));
			useStore.setState({ agentActivity: { "agent-reboot": "working" } });
			await vi.advanceTimersByTimeAsync(50);
			expect(mocks.inspectSessionsExact).not.toHaveBeenCalled();
			expect(scheduler.getTelemetry().maintenance.pending).toBe(1);
			scheduler.notifyInteraction("desktop-switch-settled");
			await vi.advanceTimersByTimeAsync(600);
			expect(mocks.inspectSessionsExact).toHaveBeenCalledOnce();
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
		} finally {
			dispose();
		}
	});

	it("disposes a focus wake before it can start an observation", async () => {
		const dispose = installAutomaticManagedRebootRecoveryService();
		window.dispatchEvent(new Event("focus"));
		dispose();
		await vi.advanceTimersByTimeAsync(600);
		expect(mocks.inspectSessionsExact).not.toHaveBeenCalled();
	});

	it.each(
		[false, true].flatMap((socketOwnerAbsent) =>
			["agent:agent-reboot", "slot", "launcher:previous", "agent:previous"].map(
				(panelId) => ({ socketOwnerAbsent, panelId }),
			),
		),
	)(
		"converges the current $panelId pane without a click (socket owner absent: $socketOwnerAbsent)",
		async ({ socketOwnerAbsent, panelId }) => {
			useStore.setState({
				layouts: {
					"desktop-1": {
						panels: {
							[panelId]: {
								contentComponent: "agent",
								params: { agentRef: { agentId: "agent-reboot" } },
							},
						},
					},
				},
			});
			const healthId = `desktop-1:${panelId}`;
			clearHmuxPaneHealth(healthId);
			const duringRecovery = observeHealthDuringRecovery(healthId);
			if (socketOwnerAbsent)
				mocks.inspectSessionsExact.mockResolvedValue([
					{
						outcome: "found",
						session: {
							...staleSourceSession(),
							hostProcessAlive: true,
							hostSocketOwnerAbsent: true,
						},
					},
				]);
			const dispose = installAutomaticManagedRebootRecoveryService();
			await vi.advanceTimersByTimeAsync(2_300);
			dispose();

			expect(mocks.inspectDisconnectedRecovery).toHaveBeenCalledWith(
				"agent-reboot",
				"conversation-exact",
				null,
			);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledWith(
				expect.objectContaining({ conversationId: "conversation-exact" }),
				{ requireSocketOwnerAbsent: socketOwnerAbsent ? true : undefined },
			);
			expect(mocks.synchronizeRehost).toHaveBeenCalledOnce();
			expect(useStore.getState().agents[0].sessionId).toBe(
				"session-after-reboot",
			);
			expect(
				emitCallsFor(mocks.emit, MANAGED_AGENT_REHOSTED_EVENT),
			).toHaveLength(1);
			expect(duringRecovery()).toMatchObject({
				state: "recovering",
				reason: "automatic_reboot_recovery",
			});
			// This pane has no terminal attached, so no frame would end it.
			expect(getHmuxPaneHealth(healthId)).toBeUndefined();
			expect(hmuxPaneRecoveryReports()).toContainEqual({
				paneHealthId: healthId,
				recoveryId: expect.any(String),
				state: "restored",
			});
		},
	);

	/** One Agent pane for `agentId` in each named Space. */
	function agentPanes(...panes: [desktopId: string, panelId: string][]) {
		return Object.fromEntries(
			panes.map(([desktopId, panelId]) => [
				desktopId,
				{
					panels: {
						[panelId]: {
							contentComponent: "agent",
							params: { agentRef: { agentId: "agent-reboot" } },
						},
					},
				},
			]),
		);
	}

	it.each([
		{ shown: "in no pane", panes: [] },
		{
			shown: "in a Space no window shows",
			panes: [["desktop-offscreen", "agent:agent-reboot"]],
		},
		{
			shown: "in two panes",
			panes: [
				["desktop-1", "agent:agent-reboot"],
				["desktop-offscreen", "slot"],
			],
		},
	] as { shown: string; panes: [string, string][] }[])(
		"restores an Agent shown $shown once, without a click (#4090)",
		async ({ panes }) => {
			useStore.setState({ layouts: agentPanes(...panes) });
			const healthIds = panes.map((pane) => pane.join(":"));
			const during: unknown[] = [];
			const inspect = mocks.inspectDisconnectedRecovery.getMockImplementation();
			mocks.inspectDisconnectedRecovery.mockImplementation(async () => {
				during.push(healthIds.map((id) => getHmuxPaneHealth(id)?.state));
				return inspect?.();
			});
			const dispose = installAutomaticManagedRebootRecoveryService();
			await vi.advanceTimersByTimeAsync(2_300);
			dispose();

			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
			expect(mocks.synchronizeRehost).toHaveBeenCalledExactlyOnceWith(
				expect.anything(),
				{ activate: false },
			);
			expect(useStore.getState().agents[0].sessionId).toBe(
				"session-after-reboot",
			);
			expect(during).toEqual([panes.map(() => "recovering")]);
			for (const id of healthIds) expect(getHmuxPaneHealth(id)).toBeUndefined();
			expect(useStore.getState().layouts).toEqual(agentPanes(...panes));
		},
	);

	it("starts many Agents one at a time, those on screen first", async () => {
		const ids = ["a", "b", "c", "d"];
		useStore.setState({
			agents: ids.map((id) => {
				const agent = sourceAgent();
				return {
					...agent,
					id,
					sessionId: `session-${id}`,
					runtimeBinding: {
						...agent.runtimeBinding!,
						sessionId: `session-${id}`,
					},
				};
			}),
			layouts: {
				"desktop-1": {
					panels: { "agent:c": { contentComponent: "agent", params: {} } },
				},
			},
		});
		mocks.inspectSessionsExact.mockResolvedValue(
			ids.map((id) => ({
				outcome: "found",
				session: { ...staleSourceSession(), sessionId: `session-${id}` },
			})),
		);
		mocks.inspectDisconnectedRecovery.mockImplementation(async (agentId) => ({
			agentId,
			sourceBinding: { sessionId: `session-${agentId}` },
			sourceLifecycle: "unavailable",
		}));
		const started: string[] = [];
		const finish: (() => void)[] = [];
		mocks.executeUnavailableRecovery.mockImplementation(({ agentId }) => {
			started.push(agentId);
			return new Promise((resolve) =>
				finish.push(() =>
					resolve({ recovery: { replacement: replacementSession() } }),
				),
			);
		});
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			for (const expected of [
				["c"],
				["c", "a"],
				["c", "a", "b"],
				["c", "a", "b", "d"],
			]) {
				await vi.advanceTimersByTimeAsync(6_000);
				expect(started).toEqual(expected);
				finish[finish.length - 1]();
			}
		} finally {
			await vi.advanceTimersByTimeAsync(0);
			dispose();
		}
	});

	it("leaves an Agent whose program had ended before the restart ended", async () => {
		useStore.setState({ layouts: {} });
		mocks.inspectSessionsExact.mockResolvedValue([
			{
				outcome: "found",
				session: {
					...staleSourceSession(),
					lifecycle: "exited",
					manifestLifecycle: "exited",
					health: "exited",
				},
			},
		]);
		const dispose = installAutomaticManagedRebootRecoveryService();
		await vi.advanceTimersByTimeAsync(20_000);
		dispose();
		expect(mocks.inspectDisconnectedRecovery).not.toHaveBeenCalled();
		expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
	});

	it.each([
		{ shown: "in no pane", panes: [] },
		{ shown: "on screen", panes: [["desktop-1", "agent:agent-reboot"]] },
	] as { shown: string; panes: [string, string][] }[])(
		"leaves an Agent that rested before the restart resting, shown $shown (#3928)",
		async ({ panes }) => {
			useStore.setState({ layouts: agentPanes(...panes) });
			// A rest stops the program, and its Host records that before it ends.
			mocks.inspectSessionsExact.mockResolvedValue([
				{
					outcome: "found",
					session: {
						...staleSourceSession(),
						lifecycle: "exited",
						manifestLifecycle: "exited",
						health: "exited",
					},
				},
			]);
			const dispose = installAutomaticManagedRebootRecoveryService();
			await vi.advanceTimersByTimeAsync(20_000);
			dispose();
			expect(mocks.inspectSessionsExact).toHaveBeenCalled();
			expect(mocks.reconcileRehost).not.toHaveBeenCalled();
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
			expect(useStore.getState().agents[0].sessionId).toBe(
				"session-before-reboot",
			);
		},
	);

	it("does not start an Agent whose worktree is gone, and says so at its pane", async () => {
		mocks.worktree.mockResolvedValue("missing");
		const dispose = installAutomaticManagedRebootRecoveryService();
		await vi.advanceTimersByTimeAsync(2_300);
		dispose();
		expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
		expect(getHmuxPaneHealth("desktop-1:agent:agent-reboot")).toMatchObject({
			state: "error",
			reason: "worktree_missing",
		});
	});

	it("leaves an off-screen Agent alone whose Host was gone before the app kept track, until it is on screen", async () => {
		localStorage.removeItem(EARLIER_LOSSES_KEY);
		useStore.setState({
			layouts: agentPanes(["desktop-offscreen", "agent:agent-reboot"]),
		});
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(20_000);
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
			useStore.setState({
				layouts: agentPanes(["desktop-1", "agent:agent-reboot"]),
			});
			await vi.advanceTimersByTimeAsync(6_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
		} finally {
			dispose();
		}
	});

	it("restores an Agent without a pane that was alive when the app began to keep track", async () => {
		localStorage.removeItem(EARLIER_LOSSES_KEY);
		useStore.setState({ layouts: {} });
		mocks.inspectSessionsExact.mockResolvedValueOnce([
			{
				outcome: "found",
				session: {
					...staleSourceSession(),
					lifecycle: "ready",
					health: "current_healthy",
				},
			},
		]);
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
			await vi.advanceTimersByTimeAsync(6_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
		} finally {
			dispose();
		}
	});

	it("does not count a pass that Dure's hiding cut short as a failed try", async () => {
		const visibility = (value: string) =>
			Object.defineProperty(document, "visibilityState", {
				configurable: true,
				value,
			});
		mocks.worktree.mockImplementationOnce(async () => {
			visibility("hidden");
			return "present";
		});
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			expect(mocks.worktree).toHaveBeenCalledOnce();
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
			visibility("visible");
			await vi.advanceTimersByTimeAsync(6_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
		} finally {
			dispose();
		}
	});

	it("waits longer after each failed try", async () => {
		const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
		mocks.executeUnavailableRecovery.mockRejectedValue(new Error("refused"));
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledTimes(1);
			await vi.advanceTimersByTimeAsync(22_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledTimes(2);
			await vi.advanceTimersByTimeAsync(22_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledTimes(2);
			await vi.advanceTimersByTimeAsync(15_000);
			expect(mocks.executeUnavailableRecovery).toHaveBeenCalledTimes(3);
		} finally {
			dispose();
			warning.mockRestore();
		}
	});

	it.each(["closed", "retargeted", "invalid-ref"])(
		"restores an Agent whose saved pane is currently %s without marking that pane",
		async (change) => {
			const params = {
				agentRef:
					change === "invalid-ref" ? null : { agentId: "another-agent" },
			};
			mocks.mountedEntries.mockReturnValue([
				[
					"desktop-1",
					{
						panels:
							change === "closed"
								? []
								: [
										{
											id: "agent:agent-reboot",
											params,
											api: { component: "agent", getParameters: () => params },
										},
									],
					},
				],
			]);
			const duringRecovery = observeHealthDuringRecovery(
				"desktop-1:agent:agent-reboot",
			);
			const dispose = installAutomaticManagedRebootRecoveryService();
			try {
				await vi.advanceTimersByTimeAsync(2_300);
				expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
				expect(duringRecovery()).toBeUndefined();
			} finally {
				dispose();
			}
		},
	);

	it("does not replace when socket absence is withdrawn at the fresh observation", async () => {
		mocks.inspectSessionsExact
			.mockResolvedValueOnce([
				{
					outcome: "found",
					session: {
						...staleSourceSession(),
						hostProcessAlive: true,
						hostSocketOwnerAbsent: true,
					},
				},
			])
			.mockResolvedValue([
				{
					outcome: "found",
					session: { ...staleSourceSession(), hostProcessAlive: true },
				},
			]);
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
			expect(mocks.synchronizeRehost).not.toHaveBeenCalled();
		} finally {
			dispose();
		}
	});

	it.each([undefined, true])(
		"keeps a live pane through a handshake failure with Host liveness %s",
		async (hostProcessAlive) => {
			const agent = sourceAgent();
			useStore.setState({ agentActivity: { [agent.id]: "working" } });
			mocks.inspectSessionsExact.mockResolvedValue([
				{
					outcome: "found",
					session: { ...staleSourceSession(), hostProcessAlive },
				},
			]);
			const dispose = installAutomaticManagedRebootRecoveryService();
			try {
				await vi.advanceTimersByTimeAsync(2_300);
				expect(mocks.inspectSessionsExact).toHaveBeenCalled();
				expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
				expect(mocks.inspectDisconnectedRecovery).not.toHaveBeenCalled();
				expect(
					getHmuxPaneHealth("desktop-1:agent:agent-reboot"),
				).toBeUndefined();

				mocks.inspectSessionsExact.mockResolvedValue([
					{
						outcome: "found",
						session: {
							...staleSourceSession(),
							hostProcessAlive,
							lifecycle: "ready",
							health: "current_healthy",
							inputAllowed: true,
							detachOnly: false,
						},
					},
				]);
				await vi.advanceTimersByTimeAsync(5_000);
				expect(useStore.getState().agents[0]).toEqual(agent);
				expect(useStore.getState().agentActivity[agent.id]).toBe("working");
				expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
				expect(mocks.synchronizeRehost).not.toHaveBeenCalled();
				expect(emitCallsFor(mocks.emit, MANAGED_AGENT_REHOSTED_EVENT)).toEqual(
					[],
				);
			} finally {
				dispose();
			}
		},
	);

	it("tells no window to wait for a session when the Agent's program had exited", async () => {
		const healthId = "desktop-1:agent:agent-reboot";
		const inspect = mocks.inspectDisconnectedRecovery.getMockImplementation();
		let duringTurn: string | undefined;
		mocks.inspectDisconnectedRecovery.mockImplementation(
			async (...args: unknown[]) => {
				duringTurn = getHmuxPaneHealth(healthId)?.state;
				return { ...(await inspect?.(...args)), sourceLifecycle: "exited" };
			},
		);
		const dispose = installAutomaticManagedRebootRecoveryService();
		await vi.advanceTimersByTimeAsync(2_300);
		// Turned down, so the next try waits as after a failed one.
		await vi.advanceTimersByTimeAsync(10_000);
		expect(mocks.inspectDisconnectedRecovery).toHaveBeenCalledOnce();
		dispose();

		expect(duringTurn).toBe("recovering");
		expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
		expect(getHmuxPaneHealth(healthId)).toBeUndefined();
		expect(
			hmuxPaneRecoveryReports().filter(
				({ paneHealthId }) => paneHealthId === healthId,
			),
		).toEqual([]);
	});

	it.each(["rejected", "deferred"])(
		"does not call a completed replacement failed when synchronization is %s, then reconciles without replacing again",
		async (outcome) => {
			const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
			if (outcome === "rejected") {
				mocks.synchronizeRehost.mockRejectedValueOnce(
					new Error("backend unavailable"),
				);
			} else {
				mocks.synchronizeRehost.mockResolvedValueOnce(null);
			}
			const dispose = installAutomaticManagedRebootRecoveryService();
			try {
				await vi.advanceTimersByTimeAsync(2_300);
				expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
				expect(
					getHmuxPaneHealth("desktop-1:agent:agent-reboot"),
				).toBeUndefined();
				expect(emitCallsFor(mocks.emit, MANAGED_AGENT_REHOSTED_EVENT)).toEqual(
					[],
				);

				const reconciliation = {
					payload: { schemaVersion: 2, agentId: "agent-reboot" },
					replacement: replacementSession(),
				};
				mocks.reconcileRehost.mockResolvedValue(reconciliation);
				mocks.synchronizeReconciledRehost.mockResolvedValue({
					payload: reconciliation.payload,
				});
				await vi.advanceTimersByTimeAsync(20_000);
				expect(mocks.synchronizeReconciledRehost).toHaveBeenCalledWith(
					withoutPane(reconciliation),
					{ activate: false },
				);
				expect(mocks.executeUnavailableRecovery).toHaveBeenCalledOnce();
				expect(
					emitCallsFor(mocks.emit, MANAGED_AGENT_REHOSTED_EVENT).length,
				).toBeGreaterThan(0);
			} finally {
				dispose();
				warning.mockRestore();
			}
		},
	);

	it.each([false, true])(
		"does not overwrite a completed successor's health after late synchronization failure (live frame: %s)",
		async (liveFrame) => {
			const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
			mocks.reconcileRehost.mockResolvedValue({
				payload: { schemaVersion: 2, agentId: "agent-reboot" },
				replacement: replacementSession(),
			});
			mocks.synchronizeReconciledRehost.mockImplementationOnce(async () => {
				if (liveFrame)
					publishHmuxPaneHealthObservation("desktop-1:agent:agent-reboot", {
						kind: "frame_presented",
						terminalEpoch: replacementFence.terminalEpoch,
						sequence: "7",
					});
				throw new Error("backend unavailable");
			});
			const dispose = installAutomaticManagedRebootRecoveryService();
			try {
				await vi.advanceTimersByTimeAsync(2_300);
				expect(getHmuxPaneHealth("desktop-1:agent:agent-reboot")?.state).toBe(
					liveFrame ? "live" : undefined,
				);
				expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
				expect(emitCallsFor(mocks.emit, MANAGED_AGENT_REHOSTED_EVENT)).toEqual(
					[],
				);
			} finally {
				dispose();
				warning.mockRestore();
			}
		},
	);

	it("retains a real failure before any completed replacement is observed", async () => {
		const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
		mocks.executeUnavailableRecovery.mockRejectedValueOnce(
			new Error("source stop refused"),
		);
		const dispose = installAutomaticManagedRebootRecoveryService();
		try {
			await vi.advanceTimersByTimeAsync(2_300);
			expect(getHmuxPaneHealth("desktop-1:agent:agent-reboot")).toMatchObject({
				state: "error",
				reason: "automatic_reboot_recovery_failed",
			});
			expect(mocks.synchronizeRehost).not.toHaveBeenCalled();
		} finally {
			dispose();
			warning.mockRestore();
		}
	});

	it("reconciles a durable successor without making the active desktop authoritative", async () => {
		useStore.setState({ activeSpaceId: "desktop-2" });
		const reconciliation = {
			payload: { schemaVersion: 2, agentId: "agent-reboot" },
			replacement: replacementSession(),
		};
		mocks.reconcileRehost.mockResolvedValueOnce(reconciliation);
		mocks.synchronizeReconciledRehost.mockResolvedValueOnce({
			projection: "applied",
			presentation: "pending",
			pane: null,
			payload: reconciliation.payload,
		});

		const dispose = installAutomaticManagedRebootRecoveryService();
		await vi.advanceTimersByTimeAsync(2_300);
		dispose();

		expect(mocks.reconcileRehost).toHaveBeenCalledWith("agent-reboot");
		expect(mocks.synchronizeReconciledRehost).toHaveBeenCalledWith(
			withoutPane(reconciliation),
			{ activate: false },
		);
		expect(mocks.executeUnavailableRecovery).not.toHaveBeenCalled();
		expect(mocks.emit).toHaveBeenCalledWith(
			"agent:managed-rehosted:v2",
			reconciliation.payload,
		);
	});
});
