import { describe, expect, it, vi } from "vitest";
import {
	hasLocalAgentOrTerminal,
	LOCAL_NETWORK_PROBE_INTERVAL_MS,
	LOCAL_NETWORK_PROBE_MAX_MS,
	localNetworkNoticeMode,
	type LocalNetworkAgentSample,
	normalizeStarterBuildUuid,
	probeLocalNetworkUntilAllowed,
	requestSettingsLocalNetwork,
} from "@/lib/settings/localNetworkNotice";

function layoutWithPanels(
	panels: Record<string, { id: string; contentComponent: string; params: Record<string, unknown> }>,
) {
	return {
		grid: {
			root: {
				type: "branch",
				data: [{ type: "leaf", data: { views: Object.keys(panels) } }],
			},
		},
		panels,
	};
}

describe("hasLocalAgentOrTerminal", () => {
	it("returns false when there are no agents or terminals", () => {
		expect(hasLocalAgentOrTerminal([], {})).toBe(false);
	});

	it("returns false when only SSH agents and SSH terminals exist", () => {
		const sshAgents: LocalNetworkAgentSample[] = [
			{
				projectId: "proj-ssh",
				sessionKind: "pty",
				runtimeBinding: {
					schemaVersion: 1,
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "box-1",
					backendProfileId: "remote-1",
					sessionId: "s-ssh",
					workspaceId: "w-ssh",
					createIdempotencyKey: "k-ssh",
					commandBridgeNonce: "n-ssh",
				},
			},
			{
				projectId: "proj-local",
				sessionKind: "pty",
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "remote-1",
					interactionSessionId: "s-chat-ssh",
				},
			},
			{
				projectId: "proj-ssh",
				sessionKind: "pty",
			},
			{
				// Legacy SSH agent without runtimeBinding or matching SSH project.
				projectId: "proj-unknown",
				sessionKind: "ssh",
			},
		];
		const sshLayouts = {
			space1: layoutWithPanels({
				p1: {
					id: "p1",
					contentComponent: "terminal",
					params: {
						binding: {
							schemaVersion: 1,
							runtime: "hmux_standalone_v1",
							source: "ssh",
							hostId: "box-1",
							sessionId: "s-ssh-1",
							workspaceId: "w-ssh-1",
							commandBridgeNonce: "nonce-1",
						},
					},
				},
				p2: {
					id: "p2",
					contentComponent: "terminal",
					params: { binding: { source: "ssh", hostId: "box-1" } },
				},
				p3: {
					id: "p3",
					contentComponent: "terminal",
					params: { hostId: "box-1" },
				},
				p4: {
					id: "p4",
					contentComponent: "ssh",
					params: {},
				},
			}),
		};
		expect(
			hasLocalAgentOrTerminal(sshAgents, sshLayouts, [
				{ id: "proj-ssh", kind: "ssh" },
				{ id: "proj-local", kind: "local" },
			]),
		).toBe(false);
	});

	it("returns true for a local terminal or Chat agent", () => {
		const localTerminalAgent: LocalNetworkAgentSample = {
			projectId: "proj-local",
			sessionKind: "pty",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "local",
				hostId: "local",
				sessionId: "s-local",
				workspaceId: "w-local",
			},
		};
		const localChatAgent: LocalNetworkAgentSample = {
			projectId: "proj-local",
			sessionKind: "pty",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "s-chat",
			},
		};
		expect(hasLocalAgentOrTerminal([localTerminalAgent], {})).toBe(true);
		expect(hasLocalAgentOrTerminal([localChatAgent], {})).toBe(true);
		// Older persisted agents without sessionKind still classify safely.
		expect(hasLocalAgentOrTerminal([{ projectId: "proj-local" }], {})).toBe(
			true,
		);
	});

	it("returns true for a local terminal pane in a saved layout", () => {
		const layouts = {
			space1: layoutWithPanels({
				t1: {
					id: "t1",
					contentComponent: "terminal",
					params: { binding: { source: "local" } },
				},
			}),
		};
		expect(hasLocalAgentOrTerminal([], layouts)).toBe(true);
	});
});

const BUILD_A = "11111111-2222-3333-4444-5555555555AA";
const BUILD_B = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";

function fakeClock() {
	let current = 0;
	const sleeps: number[] = [];
	return {
		now: () => current,
		sleeps,
		sleep: async (ms: number, signal?: AbortSignal) => {
			if (signal?.aborted) return;
			sleeps.push(ms);
			current += ms;
		},
	};
}

describe("localNetworkNoticeMode", () => {
	it("shows first-time body before any answer", () => {
		expect(
			localNetworkNoticeMode({
				answered: false,
				currentStarterBuild: BUILD_A,
			}),
		).toBe("first");
		expect(
			localNetworkNoticeMode({
				answered: false,
				currentStarterBuild: null,
			}),
		).toBe("first");
	});

	it("re-shows once after a starter build change or legacy answer without a build", () => {
		expect(
			localNetworkNoticeMode({
				answered: true,
				answeredStarterBuild: undefined,
				currentStarterBuild: BUILD_B,
			}),
		).toBe("reshown");
		expect(
			localNetworkNoticeMode({
				answered: true,
				answeredStarterBuild: BUILD_A,
				currentStarterBuild: BUILD_B,
			}),
		).toBe("reshown");
	});

	it("stays hidden when answered for the active build or when the backend reports no build", () => {
		expect(
			localNetworkNoticeMode({
				answered: true,
				answeredStarterBuild: BUILD_B,
				currentStarterBuild: BUILD_B,
			}),
		).toBe("hidden");
		expect(
			localNetworkNoticeMode({
				answered: true,
				answeredStarterBuild: undefined,
				currentStarterBuild: null,
			}),
		).toBe("hidden");
		expect(normalizeStarterBuildUuid(BUILD_A.toLowerCase())).toBe(BUILD_A);
		expect(normalizeStarterBuildUuid("not-a-uuid")).toBeUndefined();
	});
});

describe("probeLocalNetworkUntilAllowed", () => {
	it("requires two consecutive passes 3 s apart and resets streak on bounce", async () => {
		const clock = fakeClock();
		const sequence = [false, true, false, true, true];
		let idx = 0;
		const requestOnce = vi.fn(async () => ({
			underStarter: true,
			sent: sequence[idx++] ?? false,
			starterBuild: BUILD_B,
		}));

		const result = await probeLocalNetworkUntilAllowed({
			requestOnce,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(result).toEqual({
			outcome: "allowed",
			attempts: 5,
			starterBuild: BUILD_B,
		});
		expect(clock.sleeps).toEqual([
			LOCAL_NETWORK_PROBE_INTERVAL_MS,
			LOCAL_NETWORK_PROBE_INTERVAL_MS,
			LOCAL_NETWORK_PROBE_INTERVAL_MS,
			LOCAL_NETWORK_PROBE_INTERVAL_MS,
		]);
	});

	it("reports blocked only after 30 s without two consecutive passes", async () => {
		const clock = fakeClock();
		const requestOnce = vi.fn(async () => ({
			underStarter: true,
			sent: false,
			starterBuild: BUILD_B,
		}));

		const result = await probeLocalNetworkUntilAllowed({
			requestOnce,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(result).toEqual({
			outcome: "blocked",
			attempts: 11,
			starterBuild: BUILD_B,
		});
		expect(clock.now()).toBe(LOCAL_NETWORK_PROBE_MAX_MS);
	});

	it("stops immediately on first-attempt error, non-starter backend, or abort", async () => {
		const clock = fakeClock();
		const err = new Error("transport_failed");
		const failing = await probeLocalNetworkUntilAllowed({
			requestOnce: vi.fn().mockRejectedValue(err),
			now: clock.now,
			sleep: clock.sleep,
		});
		expect(failing).toEqual({
			outcome: "error",
			attempts: 1,
			starterBuild: null,
			error: err,
		});

		const notStarter = await probeLocalNetworkUntilAllowed({
			requestOnce: vi.fn().mockResolvedValue({ underStarter: false, sent: false }),
			now: clock.now,
			sleep: clock.sleep,
		});
		expect(notStarter).toEqual({
			outcome: "not_under_starter",
			attempts: 1,
			starterBuild: null,
		});

		const controller = new AbortController();
		const requestAbort = vi.fn(async () => {
			controller.abort();
			return { underStarter: true, sent: false, starterBuild: BUILD_B };
		});
		const cancelled = await probeLocalNetworkUntilAllowed({
			requestOnce: requestAbort,
			now: clock.now,
			sleep: clock.sleep,
			signal: controller.signal,
		});
		expect(cancelled).toEqual({
			outcome: "cancelled",
			attempts: 1,
			starterBuild: null,
		});
	});
});

describe("requestSettingsLocalNetwork", () => {
	it("runs the backend probe loop and records the starter build when under the starter", async () => {
		const clock = fakeClock();
		const requestViaBackend = vi.fn().mockResolvedValue({
			underStarter: true,
			sent: true,
			starterBuild: BUILD_B,
		});
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(outcome).toBe("starter");
		expect(requestViaBackend).toHaveBeenCalledTimes(2);
		expect(onStarterRequested).toHaveBeenCalledWith(BUILD_B);
		expect(requestViaApp).not.toHaveBeenCalled();
	});

	it("marks answered after 30 s when blocked under the starter without falling back to the app", async () => {
		const clock = fakeClock();
		const requestViaBackend = vi.fn().mockResolvedValue({
			underStarter: true,
			sent: false,
			starterBuild: BUILD_B,
		});
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(outcome).toBe("starter");
		expect(requestViaBackend).toHaveBeenCalledTimes(11);
		expect(onStarterRequested).toHaveBeenCalledWith(BUILD_B);
		expect(requestViaApp).not.toHaveBeenCalled();
	});

	it("falls back to the desktop app prompt when the backend is not under the starter", async () => {
		const clock = fakeClock();
		const requestViaBackend = vi.fn().mockResolvedValue({
			underStarter: false,
			sent: false,
		});
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(outcome).toBe("app_fallback");
		expect(onStarterRequested).not.toHaveBeenCalled();
		expect(requestViaApp).toHaveBeenCalledTimes(1);
	});

	it("falls back to the desktop app prompt when the backend lacks the operation", async () => {
		const clock = fakeClock();
		const requestViaBackend = vi
			.fn()
			.mockRejectedValue(new Error("backend_expectation_mismatch"));
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(outcome).toBe("app_fallback");
		expect(onStarterRequested).not.toHaveBeenCalled();
		expect(requestViaApp).toHaveBeenCalledTimes(1);
	});

	it("does not fall back to the app prompt after a mid-poll error once starter was observed, nor after abort", async () => {
		const clock = fakeClock();
		const requestViaBackend = vi
			.fn()
			.mockResolvedValueOnce({ underStarter: true, sent: false, starterBuild: BUILD_B })
			.mockRejectedValue(new Error("transient_disconnect"));
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
			now: clock.now,
			sleep: clock.sleep,
		});

		expect(outcome).toBe("starter");
		expect(onStarterRequested).toHaveBeenCalledWith(BUILD_B);
		expect(requestViaApp).not.toHaveBeenCalled();

		// Aborting while attempt 1 is in flight never triggers requestViaApp.
		const controller = new AbortController();
		const requestViaAppAborted = vi.fn().mockResolvedValue(undefined);
		const abortedOutcome = await requestSettingsLocalNetwork({
			requestViaBackend: vi.fn(async () => {
				controller.abort();
				throw new Error("cancelled_in_flight");
			}),
			requestViaApp: requestViaAppAborted,
			now: clock.now,
			sleep: clock.sleep,
			signal: controller.signal,
		});
		expect(abortedOutcome).toBe("cancelled");
		expect(requestViaAppAborted).not.toHaveBeenCalled();
	});
});
