// @vitest-environment jsdom

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { IDockviewPanelHeaderProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ManagedCreateRetrySameError } from "@/lib/hmux/managed/managedCreateResolution";
import * as inspection from "@/lib/agents/agentRuntimeProjectionInspection";
import * as refreshTiming from "@/lib/hmux/managed/managedRefreshTiming";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { useAgentUpdatingLine } from "@/components/agents/useAgentUpdate";
import { projectAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeStoreProjector";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { sayRestart } from "@/lib/agents/agentRestartToast";
import { t } from "@/lib/i18n";
import { dismissToast, showToast, subscribeToast, type ToastItem } from "@/lib/toast";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import * as runtime from "@/lib/ipc/dureAgentRuntime";
import { hmux } from "@/lib/ipc/hmux";
import { invokePaneAction } from "@/lib/workspace/pane/paneActionRegistry";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { useStore } from "@/store";
import { usePaneRehostAction } from "./usePaneRehostAction";

const mocks = vi.hoisted(() => ({
	resume: vi.fn(),
	rehost: vi.fn(),
	recovery: vi.fn(),
	wake: vi.fn(),
	error: vi.fn(),
}));
vi.mock("@/lib/sessions/managed/managedExactConversationResume", () => ({
	resumeExactManagedAgentPane: mocks.resume,
}));
vi.mock(
	"@/lib/sessions/managed/managedClosedLineageWake",
	async (original) => ({
		...(await original<
			typeof import("@/lib/sessions/managed/managedClosedLineageWake")
		>()),
		wakeClosedManagedLineage: mocks.wake,
	}),
);
vi.mock("@/lib/sessions/managed/managedBuildRehostWorkflow", () => ({
	rehostManagedBuild: mocks.rehost,
}));
vi.mock("@/lib/sessions/managed/managedBuildRehostAuthority", () => ({
	managedAgentBuildRehostSource: (agent: { id: string }) => agent.id,
}));
vi.mock("@/lib/workspace/pane/paneMenuSignals", () => ({
	requestManagedRecovery: mocks.recovery,
}));
vi.mock("@/lib/workspace/pane/paneHmuxRehostAction", () => ({
	localHmuxRehostWorkflow: vi.fn(),
	executeLocalHmuxPaneRehost: vi.fn(),
}));
vi.mock("@/lib/toast", async (original) => {
	const toast = await original<typeof import("@/lib/toast")>();
	return { ...toast, showToast: vi.fn(toast.showToast), showErrorToast: mocks.error };
});

let stack: readonly ToastItem[] = [];
subscribeToast((items) => { stack = items; });

beforeEach(() => vi.clearAllMocks());
afterEach(() => {
	cleanup();
	for (const item of stack) dismissToast(item.id);
	vi.restoreAllMocks();
	useStore.setState({ agents: [], agentRuntimeLaunchPresentation: {} });
});

it("keeps menu and named Refresh on the exact operation through the first 30 seconds", async () => {
	const binding = managedBindingFixture();
	const agent = agentFixture({ runtimeBinding: binding, conversationId: "conversation" });
	const id = "agent:agent-1";
	useStore.setState({ agents: [agent], agentActivity: { [agent.id]: "waiting" }, agentRuntimeLaunchPresentation: {} });
	const read = {
		routeAuthority: testDureBackendRouteAuthority("backend-1", "generation-1", "local"),
		selectionRevision: 1,
		launchSelection: { model: null, effort: null, permissionMode: "default" as const },
	};
	const { result } = renderHook(() => ({
		line: useAgentUpdatingLine(agent.id, id, useFinishAgentRestart(agent, id)?.text),
		...usePaneRehostAction({
			agent,
			api: { id } as IDockviewPanelHeaderProps["api"],
			commitWorkspaceLayout: undefined,
			hmuxBinding: binding,
			paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
		}),
	}));
	expect(result.current.refreshConversation).toBeDefined();
	const pendingNativeRehost = { state: "applying" as const, operationId: "held-1", startedAtMs: Date.now() };
	const inspectExact = vi.fn().mockResolvedValue({
		...read, pendingNativeRehost, state: "stable", interactionProfile: "native_cli",
		sessionId: binding.sessionId, workspaceId: binding.workspaceId,
	});
	vi.spyOn(runtime, "createDureAgentRuntimeClient").mockReturnValue({
		...runtime.createDureAgentRuntimeClient(), inspectExact,
	});
	const finish = vi.spyOn(hmux, "reconcileManagedRecovery").mockRejectedValue("hmux_recovery_busy: locked");
	act(() => projectAgentRuntimeAtRest(agent.id, undefined, "local", { ...read, pendingNativeRehost }));
	expect(result.current.line).toBeNull();
	expect(result.current.rehostBusy).toBe(false);
	act(() => useStore.setState({ agentActivity: { [agent.id]: "exited" } }));
	expect(result.current.line).toBe(t("agents.restart.restarting"));
	expect(result.current.rehostBusy).toBe(false);
	expect(result.current.rehostAvailable).toBe(false);
	expect(result.current.refreshConversation).toBeDefined();
	expect(result.current.refreshDisabled).toBe(false);
	expect(await invokePaneAction(id, "rehost")).toMatchObject({ ok: false });
	await act(async () => { result.current.refreshConversation?.(); });
	await act(async () => {
		expect(await invokePaneAction(id, "refresh")).toMatchObject({ ok: true, result: { outcome: "pending" } });
	});
	expect(finish).toHaveBeenCalledTimes(2);
	for (const [request] of finish.mock.calls) {
		expect(request).toEqual({ recoveryId: "held-1", sessionId: binding.sessionId, workspaceId: binding.workspaceId });
	}
	expect(mocks.resume).not.toHaveBeenCalled();
	expect(mocks.rehost).not.toHaveBeenCalled();
	expect(mocks.error).not.toHaveBeenCalled();
	act(() => projectAgentRuntimeAtRest(agent.id, undefined, "local", {
		...read, pendingNativeRehost: { state: "unavailable" },
	}));
	expect(result.current.line).toBeNull();
	expect(result.current.rehostBusy).toBe(false);
	expect(result.current.refreshConversation).toBeDefined();
	act(() => useStore.setState({ agentActivity: { [agent.id]: "waiting" } }));
	expect(result.current.line).toBeNull();
	expect(result.current.refreshConversation).toBeDefined();
	act(() => projectAgentRuntimeAtRest(agent.id, undefined, "local", read));
	expect(result.current.line).toBeNull();
	expect(result.current.refreshConversation).toBeDefined();
});

describe("Refresh during a held restart", () => {
	const id = "agent:agent-1";
	function held(answer: "cleared" | "moved" | "another" | "busy") {
		const binding = managedBindingFixture();
		const agent = agentFixture({ runtimeBinding: binding, conversationId: "conversation" });
		const shown = applyingRestartFixture(agent);
		useStore.setState({ agents: [agent], agentRuntimeLaunchPresentation: shown });
		const inspectExact = vi.fn().mockImplementation(async () => {
			if (answer === "moved") {
				useStore.setState({
					agents: [{ ...agent, sessionId: "next", runtimeBinding: { ...binding, sessionId: "next" } }],
					agentRuntimeLaunchPresentation: {},
				});
			}
			return {
				...shown[agent.id],
				state: "stable",
				agentId: agent.id,
				interactionProfile: "native_cli",
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
				pendingNativeRehost: answer === "busy" ? shown[agent.id]?.pendingNativeRehost
					: answer === "another" ? { state: "applying", operationId: "another" } : undefined,
			};
		});
		vi.spyOn(runtime, "createDureAgentRuntimeClient").mockReturnValue({
			...runtime.createDureAgentRuntimeClient(),
			inspectExact,
		});
		const reconcile = vi.spyOn(hmux, "reconcileManagedRecovery").mockRejectedValue("hmux_recovery_busy: locked");
		const { result } = renderHook(() => usePaneRehostAction({
			agent,
			api: { id } as IDockviewPanelHeaderProps["api"],
			commitWorkspaceLayout: undefined,
			hmuxBinding: binding,
			paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
		}));
		return { agent, result, reconcile };
	}

	it("falls through silently to ordinary Refresh when the same session is clear", async () => {
		const { agent, result, reconcile } = held("cleared");
		await act(async () => { result.current.refreshConversation?.(); });
		expect(mocks.resume).toHaveBeenCalledExactlyOnceWith(agent.id, id, "conversation", undefined);
		expect(reconcile).not.toHaveBeenCalled();
		expect(showToast).not.toHaveBeenCalled();
		expect(mocks.error).not.toHaveBeenCalled();
	});

	it("clears what was said of the restart once an ordinary Refresh works", async () => {
		const { agent, result } = held("cleared");
		sayRestart(agent.id, "The restart couldn't finish", id);
		expect(stack).toHaveLength(1);
		await act(async () => { result.current.refreshConversation?.(); });
		expect(mocks.resume).toHaveBeenCalledOnce();
		expect(stack).toEqual([]);
	});

	it("keeps the Refresh failure when the held restart has already ended", async () => {
		const { result } = held("cleared");
		mocks.resume.mockRejectedValueOnce(new Error("lost reply"));
		await act(async () => { result.current.refreshConversation?.(); });
		expect(mocks.error).toHaveBeenCalledExactlyOnceWith(
			t("workspace.refresh.failed", { error: "Error: lost reply" }),
			{ paneId: id },
		);
	});

	it.each(["moved", "another"] as const)("leaves Refresh unchanged and silent for %s", async (answer) => {
		const { reconcile } = held(answer);
		await act(async () => {
			expect(await invokePaneAction(id, "refresh")).toMatchObject({ ok: true, result: { outcome: "unchanged" } });
		});
		expect(reconcile).not.toHaveBeenCalled();
		expect(mocks.resume).not.toHaveBeenCalled();
		expect(showToast).not.toHaveBeenCalled();
		expect(mocks.error).not.toHaveBeenCalled();
	});

	it("returns pending without a notice for a named CLI or agent Refresh", async () => {
		const { reconcile } = held("busy");
		await act(async () => {
			expect(await invokePaneAction(id, "refresh")).toMatchObject({ ok: true, result: { outcome: "pending" } });
		});
		expect(reconcile).toHaveBeenCalledOnce();
		expect(showToast).not.toHaveBeenCalled();
		expect(mocks.error).not.toHaveBeenCalled();
	});

	it("names the restart when Refresh cannot finish a held operation", async () => {
		const { result, reconcile } = held("busy");
		reconcile.mockRejectedValueOnce("lost reply");
		await act(async () => { result.current.refreshConversation?.(); });
		expect(mocks.error).toHaveBeenCalledExactlyOnceWith(
			t("agents.restart.finishFailed", { error: "lost reply" }),
			{ paneId: id },
		);
	});

	it("keeps one notice in the pane for repeated UI Refresh presses", async () => {
		const { result } = held("busy");
		await act(async () => { result.current.refreshConversation?.(); });
		await act(async () => { result.current.refreshConversation?.(); });
		expect(stack).toEqual([
			expect.objectContaining({ text: t("agents.restart.restarting"), paneId: id }),
		]);
	});
});

describe("exact Refresh recovery", () => {
	it.each(["button", "pane_action"])(
		"recovers a closed checkout from %s with the same conversation",
		async (entry) => {
			const binding = managedBindingFixture();
			const agent = agentFixture({
				runtimeBinding: binding,
				conversationId: "exact-conversation",
			});
			useStore.setState({ agents: [agent] });
			mocks.resume.mockRejectedValueOnce(
				new Error(
					"session_checkout_closing: checkout claim admission is closed",
				),
			);
			mocks.wake.mockResolvedValueOnce({ state: "stable" });
			const { result } = renderHook(() =>
				usePaneRehostAction({
					agent,
					api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
					commitWorkspaceLayout: undefined,
					hmuxBinding: binding,
					paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
				}),
			);
			await act(async () => {
				if (entry === "button") result.current.refreshConversation?.();
				else
					expect(
						await invokePaneAction("agent:agent-1", "refresh"),
					).toMatchObject({ ok: true, result: { outcome: "applied" } });
			});
			await waitFor(() =>
				expect(mocks.wake).toHaveBeenCalledExactlyOnceWith(
					agent.id,
					"exact-conversation",
					binding.sessionId,
				),
			);
			expect(mocks.error).not.toHaveBeenCalled();
			expect(mocks.recovery).not.toHaveBeenCalled();
		},
	);
	it("accepts diagnostic selection only on the requested Refresh action", async () => {
		const createTiming = vi.spyOn(refreshTiming, "createManagedRefreshTiming");
		const binding = managedBindingFixture();
		const agent = agentFixture({
			runtimeBinding: binding,
			conversationId: "exact-conversation",
		});
		mocks.resume.mockResolvedValue(undefined);
		renderHook(() =>
			usePaneRehostAction({
				agent,
				api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
				commitWorkspaceLayout: undefined,
				hmuxBinding: binding,
				paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
			}),
		);
		await act(async () => {
			await invokePaneAction("agent:agent-1", "refresh", {
				brokerTiming: "yes",
			});
		});
		expect(mocks.resume).not.toHaveBeenCalled();
		await act(async () => {
			const result = await invokePaneAction("agent:agent-1", "refresh", {
				brokerTiming: true,
			});
			expect(result).toMatchObject({
				ok: true,
				result: {
					outcome: "applied",
					value: {
						timing: {
							schemaVersion: 1,
							clock: "webview_monotonic",
							checkpoints: [
								{ phase: "action.start", elapsedMs: 0 },
								{ phase: "action.complete", elapsedMs: expect.any(Number) },
							],
						},
					},
				},
			});
		});
		expect(mocks.resume).toHaveBeenLastCalledWith(
			agent.id,
			"agent:agent-1",
			"exact-conversation",
			expect.objectContaining({
				brokerTiming: true,
				timing: expect.any(Object),
			}),
		);
		expect(createTiming).toHaveBeenCalledOnce();
		await act(async () => {
			const result = await invokePaneAction("agent:agent-1", "refresh");
			expect(result).toMatchObject({ result: { outcome: "applied" } });
			if (result.ok) expect(result.result).not.toHaveProperty("value");
		});
		expect(createTiming).toHaveBeenCalledOnce();
		expect(mocks.resume).toHaveBeenLastCalledWith(
			agent.id,
			"agent:agent-1",
			"exact-conversation",
			undefined,
		);
	});
	it.each([
		"hmux_managed_create_resolution_invalid",
		"hmux_managed_launch_failed: the exact completed managed-create generation has exited",
	])("preserves the chosen conversation after %s", async (message) => {
		const binding = managedBindingFixture();
		const agent = agentFixture({
			runtimeBinding: binding,
			conversationId: "exact-conversation",
		});
		mocks.resume.mockRejectedValueOnce(
			new ManagedCreateRetrySameError(
				"create_retryable",
				"managed_create_outcome_unknown",
				message,
			),
		);
		const { result } = renderHook(() =>
			usePaneRehostAction({
				agent,
				api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
				commitWorkspaceLayout: undefined,
				hmuxBinding: binding,
				paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
			}),
		);
		act(() => result.current.refreshConversation?.());
		await waitFor(() => expect(mocks.error).toHaveBeenCalledOnce());
		expect(mocks.resume).toHaveBeenCalledWith(
			agent.id,
			"agent:agent-1",
			"exact-conversation",
			undefined,
		);
		expect(mocks.recovery).not.toHaveBeenCalled();
		expect(mocks.rehost).not.toHaveBeenCalled();
	});
});

describe("Refresh failure toast", () => {
	function renderRefresh() {
		const binding = managedBindingFixture();
		const agent = agentFixture({
			runtimeBinding: binding,
			conversationId: "exact-conversation",
		});
		return renderHook(() =>
			usePaneRehostAction({
				agent,
				api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
				commitWorkspaceLayout: undefined,
				hmuxBinding: binding,
				paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
			}),
		);
	}

	it.each([
		["create_retryable", "session_checkout_store_busy"],
		["pending", "managed_create_pending"],
		["authority_unavailable", "hmux_authority_unavailable"],
	] as const)(
		"says a %s Refresh can be tried again and names %s",
		async (reason, backendCode) => {
			mocks.resume.mockRejectedValueOnce(
				new ManagedCreateRetrySameError(
					reason,
					backendCode,
					"store is busy during prepare_session_checkout",
				),
			);
			const { result } = renderRefresh();
			act(() => result.current.refreshConversation?.());
			await waitFor(() => expect(mocks.error).toHaveBeenCalledOnce());
			const [message, options] = mocks.error.mock.calls[0];
			expect(message).toContain(backendCode);
			expect(message).toContain("store is busy during prepare_session_checkout");
			expect(options).toEqual({ paneId: "agent:agent-1" });
			expect(mocks.recovery).not.toHaveBeenCalled();
		},
	);

	it("names the cause once when the backend detail already starts with its code", async () => {
		const detail =
			"hmux_managed_create_advance_authority_unavailable: Hmux Host refused attach (TransportClosed)";
		mocks.resume.mockRejectedValueOnce(
			new ManagedCreateRetrySameError(
				"authority_unavailable",
				"hmux_managed_create_advance_authority_unavailable",
				detail,
			),
		);
		const { result } = renderRefresh();
		act(() => result.current.refreshConversation?.());
		await waitFor(() =>
			expect(mocks.error).toHaveBeenCalledExactlyOnceWith(
				t("workspace.refresh.retryable", { cause: detail }),
				{ paneId: "agent:agent-1" },
			),
		);
	});

	it.each(["local", "ssh"] as const)("reads the same %s source immediately after a failed replacement", async (source) => {
		const binding = source === "local" ? managedBindingFixture() : {
			...managedBindingFixture(), source, hostId: "host-1", backendProfileId: "remote",
			createIdempotencyKey: "create-1", commandBridgeNonce: "bridge-1",
		};
		const backendProfileId = source === "local" ? "local" : "remote";
		const agent = agentFixture({ runtimeBinding: binding, conversationId: "exact-conversation" });
		useStore.setState({ agents: [agent], agentRuntimeLaunchPresentation: {} });
		const inspect = vi.spyOn(inspection, "inspectAgentRuntimeProjection").mockResolvedValue({
			state: "stable", agentId: agent.id, interactionProfile: "native_cli",
			routeAuthority: testDureBackendRouteAuthority("backend-1", "generation-1", backendProfileId),
			selectionRevision: 1, sessionId: binding.sessionId, workspaceId: binding.workspaceId,
			launchSelection: { model: null, effort: null, permissionMode: "default" },
			pendingNativeRehost: { state: "applying", operationId: "held" },
		} as Awaited<ReturnType<typeof inspection.inspectAgentRuntimeProjection>>);
		const request = source === "local" ? mocks.resume : mocks.rehost;
		request.mockRejectedValueOnce(new Error("lost reply"));
		const { result } = renderHook(() => usePaneRehostAction({
			agent,
			api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
			commitWorkspaceLayout: undefined,
			hmuxBinding: binding,
			paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
		}));
		await act(async () => {
			if (source === "local") result.current.refreshConversation?.();
			else result.current.rehostToCurrentBuild();
		});
		await waitFor(() => expect(mocks.error).toHaveBeenCalledOnce());
		expect(request).toHaveBeenCalledOnce();
		if (source === "ssh") {
			expect(mocks.error).toHaveBeenCalledWith(
				t("agents.restart.finishFailed", { error: "Error: lost reply" }),
				{ paneId: "agent:agent-1" },
			);
		}
		expect(inspect).toHaveBeenCalledExactlyOnceWith({ agentId: agent.id, backendProfileId });
		expect(result.current.refreshConversation).toBeDefined();
		expect(result.current.refreshDisabled).toBe(false);
		expect(result.current.rehostAvailable).toBe(false);
		expect(result.current.rehostBusy).toBe(false);
	});

	it("clears only this agent's failure when a pane restart succeeds on retry", async () => {
		const toast = await vi.importActual<typeof import("@/lib/toast")>("@/lib/toast");
		mocks.error.mockImplementationOnce(toast.showErrorToast);
		const other = toast.showErrorToast("Other failure", { paneId: "agent:other" });
		const binding = {
			...managedBindingFixture(), source: "ssh" as const, hostId: "host-1", backendProfileId: "remote",
			createIdempotencyKey: "create-1", commandBridgeNonce: "bridge-1",
		};
		const agent = agentFixture({ runtimeBinding: binding });
		useStore.setState({ agents: [agent] });
		vi.spyOn(inspection, "inspectAgentRuntimeProjection").mockRejectedValue(new Error("offline"));
		mocks.rehost.mockRejectedValueOnce(new Error("lost reply")).mockResolvedValueOnce(undefined);
		const { result } = renderHook(() => usePaneRehostAction({
			agent,
			api: { id: "agent:agent-1" } as IDockviewPanelHeaderProps["api"],
			commitWorkspaceLayout: undefined,
			hmuxBinding: binding,
			paneParamsRef: { current: { binding, sessionId: binding.sessionId } },
		}));
		await act(async () => { result.current.rehostToCurrentBuild(); });
		expect(stack.filter((item) => item.severity === "error")).toHaveLength(2);
		await act(async () => { result.current.rehostToCurrentBuild(); });
		expect(stack.filter((item) => item.severity === "error").map((item) => item.id)).toEqual([other]);
	});

	it("keeps the raw cause for any other Refresh failure", async () => {
		mocks.resume.mockRejectedValueOnce(new Error("hmux_launch_failed: boom"));
		const { result } = renderRefresh();
		act(() => result.current.refreshConversation?.());
		await waitFor(() =>
			expect(mocks.error).toHaveBeenCalledExactlyOnceWith(
				t("workspace.refresh.failed", {
					error: "Error: hmux_launch_failed: boom",
				}),
				{ paneId: "agent:agent-1" },
			),
		);
	});
});
