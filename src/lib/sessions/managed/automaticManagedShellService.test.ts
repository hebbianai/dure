// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	getFrameBudgetScheduler,
	resetFrameBudgetSchedulerForTest,
} from "@/lib/scheduling/frameBudgetScheduler";
import { installAutomaticManagedShellService } from "@/lib/sessions/managed/automaticManagedShellService";
import { resetManagedControlPlaneObservationForTest } from "@/lib/sessions/managed/managedControlPlaneObservation";
import {
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
	hmuxPaneRecoveryReports,
	publishHmuxPaneHealthObservation,
} from "@/lib/terminal/hmuxPaneHealthStore";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	beginPaneActionProgress,
	paneActionPending,
} from "@/lib/workspace/pane/paneActionRegistry";
import { useStore } from "@/store";
import { stopFenceFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({
	inspectSessionsExact: vi.fn(),
	restoreStandaloneShell: vi.fn(),
	standaloneShellPane: { readParameters: () => undefined, persistParameters: () => {} },
	upgradeManagedShell: vi.fn(),
	promote: vi.fn(),
	sweep: vi.fn(),
	stop: vi.fn(),
	publish: vi.fn(),
	visibleDesktopIds: new Set<string>(),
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
		visibleDesktopIds: new Set(mocks.visibleDesktopIds),
	}),
}));

vi.mock("@/lib/hmux/standalone/standaloneShellRestore", () => ({
	restoreStandaloneShell: mocks.restoreStandaloneShell,
	standaloneShellPaneById: async () => mocks.standaloneShellPane,
}));

vi.mock("@/lib/hmux/managed/managedHmuxShellUpgrade", () => ({
	tryUpgradeManagedHmuxShell: mocks.upgradeManagedShell,
}));

vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	mountedDockviewEntries: () => [],
}));

vi.mock("@/lib/hmux/standalone/hmuxStandaloneRollout", () => ({
	hmuxManagedShellReady: () => Promise.resolve(true),
}));

vi.mock("@/lib/workspace/layout/layoutPushChannel", () => ({
	publishLayoutPush: mocks.publish,
}));

vi.mock("@/lib/ipc", () => ({
	hmux: {
		inspectSessionsExact: mocks.inspectSessionsExact,
		promoteAppStandaloneShell: mocks.promote,
		sweepAppStandaloneShell: mocks.sweep,
		stopManaged: mocks.stop,
	},
}));

const source = hmuxStandaloneBinding("source-session", "workspace-1");
const targetStopFence = stopFenceFixture({
	hostInstanceId: "host-1",
	terminalEpoch: "target-epoch",
});

function sourceLayout() {
	return {
		panels: {
			"term:source-session": {
				contentComponent: "terminal",
				params: {
					sessionId: source.sessionId,
					cwd: "/repo",
					binding: source,
				},
			},
		},
	};
}

function sourceSession(patch: Record<string, unknown> = {}) {
	return {
		sessionId: source.sessionId,
		workspaceId: source.workspaceId,
		sessionClass: "standalone" as const,
		lifecycle: "ready" as const,
		manifestLifecycle: "ready" as const,
		health: "current_healthy" as const,
		inputAllowed: true,
		detachOnly: false,
		terminalEpoch: "source-epoch",
		outputSeq: "1",
		capabilities: [],
		retirementPolicy: {
			kind: "after_graceful_last_client_departure_v1" as const,
			gracePeriodMs: 2_000,
		},
		...patch,
	};
}

function promotionReceipt() {
	return {
		sourceSessionId: source.sessionId,
		sourceWorkspaceId: source.workspaceId,
		sourceTerminalEpoch: "source-epoch",
		cwd: "/repo",
		target: {
			idempotencyKey: "promote_shell_test",
			outcome: "created" as const,
			session: {
				...sourceSession(),
				sessionId: "managed-target",
				sessionClass: "managed" as const,
				terminalEpoch: "target-epoch",
				stopFence: targetStopFence,
				retirementPolicy: undefined,
			},
		},
	};
}

/** How a pane's recovery was settled, as the other windows hear it. */
const settled = (id: string) =>
	hmuxPaneRecoveryReports().find(({ paneHealthId }) => paneHealthId === id)
		?.state;

beforeEach(() => {
	vi.useFakeTimers();
	resetFrameBudgetSchedulerForTest();
	vi.setSystemTime(new Date("2026-07-31T00:00:00Z"));
	mocks.visibleDesktopIds.clear();
	// 고정 epoch 재설정 아래에서 이전 테스트의 공유 관측 캐시가 TTL 안으로
	// 보일 수 있다 — 테스트마다 모듈 전역 상태를 격리한다.
	resetManagedControlPlaneObservationForTest();
	Object.defineProperty(document, "visibilityState", {
		configurable: true,
		value: "visible",
	});
	mocks.inspectSessionsExact.mockResolvedValue([
		{ outcome: "found", session: sourceSession() },
	]);
	mocks.promote.mockResolvedValue(promotionReceipt());
	mocks.sweep.mockResolvedValue({ state: "retirement_armed" });
	clearHmuxPaneHealth("desktop-1:term:managed-shell-source");
	clearHmuxPaneHealth("desktop-1:term:source-session");
	useStore.setState({
		spaces: [{ id: "desktop-1", name: "Desktop" }] as never,
		activeSpaceId: "another-desktop",
		layouts: { "desktop-1": sourceLayout() },
		agents: [],
		sessionAgent: {},
		hmuxSessionMetadata: {},
	});
});

afterEach(() => {
	vi.clearAllMocks();
	resetFrameBudgetSchedulerForTest();
	vi.useRealTimers();
});

describe("automatic managed shell service", () => {
	it("coalesces focus and visibility wakes behind foreground admission", async () => {
		const scheduler = getFrameBudgetScheduler();
		const dispose = installAutomaticManagedShellService();
		try {
			scheduler.notifyInteraction("desktop-switch-start");
			window.dispatchEvent(new Event("focus"));
			document.dispatchEvent(new Event("visibilitychange"));
			await vi.advanceTimersByTimeAsync(50);
			expect(mocks.inspectSessionsExact).not.toHaveBeenCalled();
			expect(scheduler.getTelemetry().maintenance.pending).toBe(1);
			scheduler.notifyInteraction("desktop-switch-settled");
			await vi.advanceTimersByTimeAsync(600);
			expect(mocks.inspectSessionsExact).toHaveBeenCalledOnce();
			expect(mocks.promote).not.toHaveBeenCalled();
		} finally {
			dispose();
		}
	});

	describe("a visible managed shell whose Host is gone", () => {
		const binding = {
			...hmuxManagedBinding(
				"managed-shell-source",
				"dure-local-shells-v1",
				undefined,
				undefined,
				stopFenceFixture({ terminalEpoch: "managed-shell-source-epoch" }),
			),
			createIdempotencyKey: "shell_managed-shell-source",
		};

		beforeEach(() => {
			mocks.visibleDesktopIds.add("desktop-1");
			mocks.inspectSessionsExact.mockResolvedValue([
				{
					outcome: "found",
					session: sourceSession({
						sessionId: binding.sessionId,
						workspaceId: binding.workspaceId,
						sessionClass: "managed",
						lifecycle: "unavailable",
						health: "stale_transport",
						hostProcessAlive: false,
						inputAllowed: false,
						detachOnly: true,
						terminalEpoch: binding.stopFence?.terminalEpoch,
						stopFence: binding.stopFence,
					}),
				},
			]);
			useStore.setState({
				layouts: {
					"desktop-1": {
						panels: {
							"term:managed-shell-source": {
								contentComponent: "terminal",
								params: {
									sessionId: binding.sessionId,
									cwd: "/repo",
									binding,
								},
							},
						},
					},
				},
			});
			mocks.upgradeManagedShell.mockImplementation(
				async (_params, claim: () => Promise<boolean>) =>
					(await claim()) ? { upgrade: { outcome: "rehosted" } } : null,
			);
		});

		async function runOnePass() {
			const dispose = installAutomaticManagedShellService();
			await vi.advanceTimersByTimeAsync(2_300);
			dispose();
		}

		it.each([
			["after a reboot, before its Host reported", {}],
			["while the app was attached to it", { [binding.sessionId]: null }],
		])("restarts without a click %s", async (_when, sessionAgent) => {
			useStore.setState({ sessionAgent });
			const paneHealthId = "desktop-1:term:managed-shell-source";
			let duringRestart: string | undefined;
			mocks.upgradeManagedShell.mockImplementation(
				async (_params, claim: () => Promise<boolean>) => {
					duringRestart = getHmuxPaneHealth(paneHealthId)?.state;
					return (await claim()) ? { upgrade: { outcome: "rehosted" } } : null;
				},
			);

			await runOnePass();

			expect(mocks.upgradeManagedShell).toHaveBeenCalledExactlyOnceWith(
				{
					targetPanelId: "term:managed-shell-source",
					confirmRestart: true,
					forceRestart: true,
					activate: false,
				},
				expect.any(Function),
			);
			await expect(
				mocks.upgradeManagedShell.mock.results[0]?.value,
			).resolves.toEqual({ upgrade: { outcome: "rehosted" } });
			expect(duringRestart).toBe("recovering");
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
			expect(settled(paneHealthId)).toBe("restored");
		});

		it("keeps the pane's own health when its Host turns out to be back", async () => {
			const paneHealthId = "desktop-1:term:managed-shell-source";
			publishHmuxPaneHealthObservation(paneHealthId, {
				kind: "frame_presented",
				terminalEpoch: "managed-shell-source-epoch",
				sequence: "7",
			});
			mocks.upgradeManagedShell.mockResolvedValue(null);

			await runOnePass();

			expect(mocks.upgradeManagedShell).toHaveBeenCalledOnce();
			expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
				state: "live",
				presentedSequence: "7",
			});
			expect(settled(paneHealthId)).toBeUndefined();
		});

		it("stays as it is when a provider ran in it", async () => {
			useStore.setState({ sessionAgent: { [binding.sessionId]: "claude" } });

			await runOnePass();

			expect(mocks.upgradeManagedShell).not.toHaveBeenCalled();
			expect(
				getHmuxPaneHealth("desktop-1:term:managed-shell-source"),
			).toBeUndefined();
		});
	});

	describe("a visible standalone shell whose Host is gone", () => {
		const paneHealthId = "desktop-1:term:source-session";

		beforeEach(() => {
			mocks.visibleDesktopIds.add("desktop-1");
			mocks.inspectSessionsExact.mockResolvedValue([
				{
					outcome: "found",
					session: sourceSession({
						lifecycle: "unavailable",
						health: "stale_transport",
						hostProcessAlive: false,
						inputAllowed: false,
						detachOnly: true,
					}),
				},
			]);
		});

		async function runOnePass() {
			const dispose = installAutomaticManagedShellService();
			await vi.advanceTimersByTimeAsync(2_300);
			dispose();
		}

		it("comes back without a click, as the pane's one replacement", async () => {
			let replacingWhileRestoring = false;
			let duringRestore: string | undefined;
			mocks.restoreStandaloneShell.mockImplementation(async () => {
				duringRestore = getHmuxPaneHealth(paneHealthId)?.state;
				replacingWhileRestoring = paneActionPending(
					"term:source-session",
					"rehost",
				);
				return "restored";
			});

			await runOnePass();

			expect(mocks.restoreStandaloneShell).toHaveBeenCalledExactlyOnceWith(
				mocks.standaloneShellPane,
				source,
			);
			// Its own fresh-shell recovery and its Rehost wait for this one.
			expect(replacingWhileRestoring).toBe(true);
			expect(paneActionPending("term:source-session", "rehost")).toBe(false);
			expect(duringRestore).toBe("recovering");
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
			expect(settled(paneHealthId)).toBe("restored");
		});

		it("tells no window to wait for a session when there was nothing to restore", async () => {
			mocks.restoreStandaloneShell.mockResolvedValue("settled");

			await runOnePass();

			expect(mocks.restoreStandaloneShell).toHaveBeenCalledOnce();
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
			expect(settled(paneHealthId)).toBeUndefined();
		});

		it("stays as it is when an agent ran in it", async () => {
			useStore.setState({ sessionAgent: { [source.sessionId]: "claude" } });

			await runOnePass();

			expect(mocks.restoreStandaloneShell).not.toHaveBeenCalled();
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
		});

		it("leaves the shell to a Rehost already running in its pane", async () => {
			const finish = beginPaneActionProgress("term:source-session", "rehost");
			try {
				await runOnePass();
			} finally {
				finish();
			}

			expect(mocks.restoreStandaloneShell).not.toHaveBeenCalled();
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
		});

		it("says the connection failed and tries again later when it can't come back", async () => {
			mocks.restoreStandaloneShell.mockRejectedValue(new Error("create failed"));
			const dispose = installAutomaticManagedShellService();
			await vi.advanceTimersByTimeAsync(2_300);
			expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
				state: "error",
				reason: "automatic_standalone_recovery_failed",
			});
			await vi.advanceTimersByTimeAsync(20_000);
			dispose();

			expect(mocks.restoreStandaloneShell).toHaveBeenCalledTimes(2);
		});
	});

	it("promotes after dwell, journals the layout, then retires the exact source", async () => {
		const dispose = installAutomaticManagedShellService();
		// 마지막 틱 발화 + maintenance 레인 슬라이스(폴백 시계 250ms 이내) 경과.
		await vi.advanceTimersByTimeAsync(20_000 + 300);
		dispose();

		expect(mocks.promote).toHaveBeenCalledOnce();
		expect(mocks.sweep).toHaveBeenCalledWith(
			"source-session",
			"workspace-1",
			"source-epoch",
			"managed-target",
			"workspace-1",
			"target-epoch",
		);
		const params = (
			useStore.getState().layouts["desktop-1"] as ReturnType<
				typeof sourceLayout
			>
		).panels["term:source-session"].params as Record<string, unknown>;
		expect(params).toMatchObject({
			sessionId: "managed-target",
			binding: {
				runtime: "hmux_managed_v1",
				sessionId: "managed-target",
				createIdempotencyKey: "promote_shell_test",
				stopFence: targetStopFence,
			},
		});
		expect(params.managedShellMigration).toBeUndefined();
		expect(mocks.publish).toHaveBeenCalled();
	});

	it("keeps a busy-source marker and retries retirement without creating twice", async () => {
		mocks.sweep
			.mockResolvedValueOnce({
				state: "session_preserved",
				reason: "provider_busy",
			})
			.mockResolvedValueOnce({ state: "retirement_armed" });
		const dispose = installAutomaticManagedShellService();
		await vi.advanceTimersByTimeAsync(20_000 + 300);
		const pendingParams = (
			useStore.getState().layouts["desktop-1"] as ReturnType<
				typeof sourceLayout
			>
		).panels["term:source-session"].params as Record<string, unknown>;
		expect(pendingParams.managedShellMigration).toBeDefined();

		await vi.advanceTimersByTimeAsync(5_000 + 300);
		dispose();

		expect(mocks.promote).toHaveBeenCalledOnce();
		expect(mocks.sweep).toHaveBeenCalledTimes(2);
		const settledParams = (
			useStore.getState().layouts["desktop-1"] as ReturnType<
				typeof sourceLayout
			>
		).panels["term:source-session"].params as Record<string, unknown>;
		expect(settledParams.managedShellMigration).toBeUndefined();
	});
});
