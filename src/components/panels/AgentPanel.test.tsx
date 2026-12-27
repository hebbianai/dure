// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentConversationHistoryActionLease } from "@/components/agents/AgentConversationHistoryControl";
import { usePaneRehostAction } from "@/components/workspace/usePaneRehostAction";
import { AgentPanel } from "@/components/panels/AgentPanel";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import { t } from "@/lib/i18n";
import * as toast from "@/lib/toast";
import { normalizePersistedPaneDefinition } from "@/lib/workspace/layout/persistedPaneLayout";
import { beginPaneActionProgress } from "@/lib/workspace/pane/paneActionRegistry";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import * as projector from "@/lib/agents/agentRuntimeStoreProjector";
import * as runtime from "@/lib/ipc/dureAgentRuntime";
import * as sessions from "@/lib/ipc/sessions";
import { hmux } from "@/lib/ipc/hmux";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	agent: undefined as Agent | undefined,
	useAgentPanelState: vi.fn(),
	nativeProps: undefined as Record<string, unknown> | undefined,
	structuredProps: undefined as Record<string, unknown> | undefined,
}));

vi.mock("@/components/panels/useAgentPanelState", () => ({
	useAgentPanelState: mocks.useAgentPanelState,
}));

vi.mock("@/components/panels/NativeAgentPanel", () => ({
	NativeAgentPanel: (props: { agent: Agent }) => {
		mocks.nativeProps = props;
		return (
			<div data-agent-id={props.agent.id} data-testid="native-agent-panel" />
		);
	},
}));

vi.mock("@/components/panels/StructuredAgentPanel", () => ({
	StructuredAgentPanel: (props: { agent: Agent }) => {
		mocks.structuredProps = props;
		return (
			<div
				data-agent-id={props.agent.id}
				data-testid="structured-agent-panel"
			/>
		);
	},
}));

function props(
	panelId = "agent:agent-1",
	params: Record<string, unknown> = { agentRef: { agentId: "agent-1" } },
): AgentPanelDockProps {
	return {
		api: {
			id: panelId,
			isVisible: true,
			onDidVisibilityChange: () => ({ dispose: () => {} }),
		},
		params,
	} as unknown as AgentPanelDockProps;
}

function structuredAgent(): Agent {
	return agentFixture({
		id: "agent-1",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
	});
}

function deferred<T>() {
	let resolve!: (value: T | PromiseLike<T>) => void;
	const promise = new Promise<T>((settle) => {
		resolve = settle;
	});
	return { promise, resolve };
}

describe("AgentPanel", () => {
	beforeEach(() => {
		mocks.agent = undefined;
		mocks.nativeProps = undefined;
		mocks.structuredProps = undefined;
		mocks.useAgentPanelState.mockReset();
		mocks.useAgentPanelState.mockImplementation(() => ({
			agent: mocks.agent,
			backendManaged: true,
			onStructuredRuntimeInvalidated: vi.fn(),
		}));
	});

	afterEach(cleanup);

	it.each(["pane:opaque", "agent:previous"])(
		"reads the explicit target of %s without renaming the pane",
		(paneId) => {
			mocks.agent = structuredAgent();
			render(
				<AgentPanel
					{...props(paneId, {
						agentRef: { agentId: "agent-1" },
						agentId: "stale",
					})}
				/>,
			);
			expect(mocks.useAgentPanelState).toHaveBeenCalledWith("agent-1", paneId);
		},
	);

	it.each([null, {}, { agentId: "" }])(
		"does not fall back to the old ID when the explicit target is unresolved (%j)",
		(agentRef) => {
			render(<AgentPanel {...props("agent:previous", { agentRef })} />);
			expect(mocks.useAgentPanelState).toHaveBeenCalledWith(
				"",
				"agent:previous",
			);
			expect(screen.getByText(t("common.unavailable"))).toBeTruthy();
		},
	);

	it("mounts a restored legacy reference without trusting copied runtime parameters", () => {
		mocks.agent = structuredAgent();
		const restored = normalizePersistedPaneDefinition("agent:agent-1", {
			contentComponent: "agent",
			params: {
					agentId: "agent-stale",
					binding: { sessionId: "session-stale" },
			},
		}) as { params: Record<string, unknown> };

		render(<AgentPanel {...props("agent:agent-1", restored.params)} />);

		expect(mocks.useAgentPanelState).toHaveBeenCalledWith(
			"agent-1",
			"agent:agent-1",
		);
		expect(
			screen
				.getByTestId("structured-agent-panel")
				.getAttribute("data-agent-id"),
		).toBe("agent-1");
		expect(mocks.structuredProps?.onRuntimeInvalidated).toBe(
			mocks.useAgentPanelState.mock.results[0]?.value
				.onStructuredRuntimeInvalidated,
		);
	});

	it("does not infer a mounted Agent from a missing reference", () => {
		render(<AgentPanel {...props("agent:agent-1", {})} />);
		expect(mocks.useAgentPanelState).toHaveBeenCalledWith("", "agent:agent-1");
		expect(screen.getByText(t("common.unavailable"))).toBeTruthy();
		expect(mocks.nativeProps).toBeUndefined();
		expect(mocks.structuredProps).toBeUndefined();
	});

	it("keeps a missing Agent pane visible without inspecting or deleting it", () => {
		render(<AgentPanel {...props()} />);

		expect(screen.getByText(t("common.unavailable"))).toBeTruthy();
	});

	it.each(["same", "ssh", "cleared", "changed", "recent", "unavailable", "refresh-unavailable", "skew", "busy", "ssh-busy", "in-flight", "failed", "retry"] as const)(
		"after 30 seconds a dead Host offers only its own operation, freshly read as %s",
		async (answer) => {
			const initial = useStore.getState();
			vi.useFakeTimers();
			try {
				const ssh = answer === "ssh" || answer === "ssh-busy";
				const warning = vi.spyOn(toast, "showToast").mockReturnValue(1);
				const error = vi.spyOn(toast, "showErrorToast").mockReturnValue(1);
				const profileId = ssh ? "host-1" : "local";
				const agent = managedAgentFixture(ssh ? {
					runtimeBinding: {
						schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh",
						hostId: profileId, backendProfileId: profileId, sessionId: "session-1",
						workspaceId: "workspace-1", commandBridgeNonce: "nonce", createIdempotencyKey: "create-1",
					},
				} : {});
				mocks.agent = agent;
				const pending = { state: "applying" as const, operationId: "held-1", startedAtMs: Date.now() + (answer === "skew" ? 600_000 : -29_000) };
				const routeAuthority = testDureBackendRouteAuthority(profileId, "gen-1", profileId);
				const presentation = {
					ownerKey: agentRuntimePresentationOwnerKey(agent),
					routeAuthority,
					selectionRevision: 1,
					launchSelection: { model: null, effort: null, permissionMode: "default" as const },
					pendingNativeRehost: pending,
				};
				useStore.setState({
					agents: [agent],
					sshHosts: [{ id: "host-1", name: "build", host: "backend.example.test", port: 22, user: "dure", auth: "auto" }],
					agentActivity: { [agent.id]: "exited" },
					agentRuntimeLaunchPresentation: { [agent.id]: presentation },
				});
				const fresh = {
					same: pending,
					skew: pending,
					busy: pending,
					"ssh-busy": pending,
					"in-flight": pending,
					failed: pending,
					retry: pending,
					ssh: pending,
					cleared: undefined,
					changed: { ...pending, operationId: "held-2" },
					recent: { ...pending, startedAtMs: Date.now() },
					unavailable: { state: "unavailable" },
					"refresh-unavailable": { state: "unavailable" },
				}[answer];
				const inspect = vi.fn().mockResolvedValue({
					...presentation,
					agentId: agent.id,
					state: "stable",
					interactionProfile: "native_cli",
					sessionId: "session-1",
					workspaceId: "workspace-1",
					pendingNativeRehost: fresh,
				});
				const result = { sessionId: "replacement" };
				const publish = vi.fn().mockResolvedValue(result);
				const client = runtime.createDureAgentRuntimeClient();
				vi.spyOn(runtime, "createDureAgentRuntimeClient").mockReturnValue({
					...client, inspect: vi.fn(), inspectExact: inspect, reconcileNativeRehost: publish,
				});
				const project = vi.spyOn(projector, "projectAgentRuntimeTransition").mockReturnValue(presentation);
				vi.spyOn(sessions, "remoteHmuxKnownHostTrust").mockResolvedValue({
					schemaVersion: 1, hostId: "host-1", hostKeyFingerprints: ["SHA256:abcdefghijklmnop"],
				});
				const generation = {
					runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "1",
					hostInstanceId: "host-1", terminalEpoch: "term-1", workspaceId: "workspace-1",
				};
				const remoteFinish = vi.spyOn(sessions, "remoteHmuxManagedRehostReconcile").mockResolvedValue({
					operationId: "held-1", bridgeNonce: "nonce", conversationId: "conversation-1", replayed: false,
					sourceStopReceipt: {
						...generation, sessionId: "session-1", stopId: "stop-1",
						outcome: "already_exited", exitReason: "exited",
					},
					replacement: {
						...generation, terminalEpoch: "term-2", sessionId: "replacement", idempotencyKey: "create-2",
						providerId: agent.provider, permissionMode: "default",
					},
				});
				const remoteStart = vi.spyOn(sessions, "remoteHmuxManagedRehost");
				const start = vi.spyOn(hmux, "executeRecovery");
				const finish = vi.spyOn(hmux, "reconcileManagedRecovery").mockResolvedValue({
					action: "replace_ai_provider_with_explicit_conversation", outcome: "replaced",
					replayed: false, operationId: "held-1", sourceSessionId: "session-1",
				});
				if (answer === "busy") finish.mockRejectedValueOnce("hmux_recovery_busy: operation locked");
				if (answer === "ssh-busy") remoteFinish.mockRejectedValueOnce(
					"hmux_remote_managed_rehost_refused: the remote managed broker refused rehost (hmux_recovery_busy): locked",
				);
				const mounted = render(<AgentPanel {...props()} />);
				if (answer === "skew") {
					act(() => { vi.advanceTimersByTime(29_000); });
					mounted.unmount();
					render(<AgentPanel {...props()} />);
				}
				expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
				const name = t("agents.restart.finish");
				act(() => { vi.advanceTimersByTime(999); });
				expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
				expect(screen.getByRole("status").querySelector(".dure-loader")).toBeTruthy();
				expect(screen.queryByRole("button", { name })).toBeNull();
				act(() => { vi.advanceTimersByTime(1); });
				expect(screen.getByRole("status").querySelector(".dure-loader")).toBeNull();
				expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
				expect(screen.queryByText(t("agents.restart.restarting"))).toBeNull();
				const button = screen.getByRole("button", { name });
				expect(button.classList.contains("text-foreground")).toBe(true);
				// The button stands there because the pane may not reconnect by itself.
				expect(screen.queryByText(t("workspace.rehost.progressDescription"))).toBeNull();
				expect(inspect).not.toHaveBeenCalled();
				if (answer === "failed" || answer === "retry") {
					const dismiss = vi.spyOn(toast, "dismissToast");
					error.mockReturnValue(answer === "retry" ? 42 : 41);
					inspect.mockRejectedValueOnce("lost reply");
					await act(async () => { fireEvent.click(button); });
					expect(button.hasAttribute("disabled")).toBe(false);
					expect(finish).not.toHaveBeenCalled();
					if (answer === "failed") {
						expect(error).toHaveBeenCalledExactlyOnceWith(
							t("agents.restart.finishFailed", { error: "lost reply" }),
							{ paneId: props().api.id },
						);
					} else {
						expect(error).toHaveBeenCalledOnce();
						expect(dismiss).not.toHaveBeenCalledWith(42);
						await act(async () => { fireEvent.click(button); });
						expect(publish).toHaveBeenCalledOnce();
						expect(dismiss).toHaveBeenCalledWith(42);
					}
					return;
				}
				if (answer === "refresh-unavailable") {
					const pane = renderHook(() => usePaneRehostAction({
						agent,
						api: props().api,
						commitWorkspaceLayout: undefined,
						hmuxBinding: agent.runtimeBinding,
						paneParamsRef: { current: { sessionId: agent.sessionId, binding: agent.runtimeBinding } },
					}));
					await act(async () => { pane.result.current.refreshConversation?.(); });
					expect(warning).toHaveBeenCalledExactlyOnceWith(
						t("workspace.refresh.success"), { paneId: props().api.id },
					);
				} else if (answer === "in-flight") {
					const gate = deferred<unknown>();
					const read = inspect.getMockImplementation()!;
					inspect.mockReturnValueOnce(gate.promise);
					fireEvent.click(button);
					expect(button.hasAttribute("disabled")).toBe(true);
					expect(button.textContent).toBe(name);
					expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
					expect(screen.getByRole("status").querySelector(".dure-loader")).toBeNull();
					await act(async () => gate.resolve(await read()));
					expect(button.hasAttribute("disabled")).toBe(false);
				} else {
					await act(async () => {
						fireEvent.click(button);
						fireEvent.click(button);
					});
				}
				if (answer === "busy" || answer === "ssh-busy") {
					expect(error).not.toHaveBeenCalled();
					expect(inspect).toHaveBeenCalledTimes(2);
					expect(publish).not.toHaveBeenCalled();
					expect(ssh ? remoteFinish : finish).toHaveBeenCalledOnce();
					expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
					expect(button.hasAttribute("disabled")).toBe(false);
					return;
				}
				expect(inspect).toHaveBeenCalledExactlyOnceWith(agent.id, routeAuthority);
				expect(start).not.toHaveBeenCalled();
				expect(remoteStart).not.toHaveBeenCalled();
				if (ssh) {
					expect(remoteFinish).toHaveBeenCalledExactlyOnceWith({
						operationId: "held-1", sourceSessionId: "session-1", sourceWorkspaceId: "workspace-1",
						bridgeNonce: "nonce", target: expect.objectContaining({ hostId: profileId }),
					});
					expect(finish).not.toHaveBeenCalled();
				} else {
					expect(remoteFinish).not.toHaveBeenCalled();
				}
				const localFinish = answer === "same" || answer === "skew" ||
					answer === "in-flight" || answer === "refresh-unavailable";
				if (localFinish) {
					expect(finish).toHaveBeenCalledExactlyOnceWith({
						recoveryId: "held-1", sessionId: "session-1", workspaceId: "workspace-1",
					});
				}
				if (localFinish || ssh) {
					expect(publish).toHaveBeenCalledExactlyOnceWith({
						agentId: agent.id, operationId: "held-1", routeAuthority,
						sourceSessionId: "session-1", sourceWorkspaceId: "workspace-1",
					});
					expect(project).toHaveBeenCalledExactlyOnceWith(agent.id, result, profileId);
				} else {
					expect(finish).not.toHaveBeenCalled();
					expect(publish).not.toHaveBeenCalled();
					if (answer === "recent") expect(screen.queryByRole("button", { name })).toBeNull();
					if (answer === "cleared" || answer === "changed") {
						expect(warning).not.toHaveBeenCalled();
						expect(error).not.toHaveBeenCalled();
					}
					if (answer === "unavailable") {
						expect(warning).toHaveBeenCalledWith(t("agents.restart.checkFailed"), { paneId: props().api.id });
						expect(screen.getByRole("button", { name }).hasAttribute("disabled")).toBe(false);
					}
					expect(useStore.getState().agentRuntimeLaunchPresentation[agent.id]?.pendingNativeRehost)
						.toEqual(answer === "unavailable" ? pending : fresh);
				}
			} finally {
				cleanup();
				vi.restoreAllMocks();
				vi.useRealTimers();
				useStore.setState(initial);
			}
		},
	);

	it("routes a native Agent directly to its terminal surface", () => {
		mocks.agent = agentFixture({ id: "agent-1" });

		render(<AgentPanel {...props()} />);

		expect(
			screen.getByTestId("native-agent-panel").getAttribute("data-agent-id"),
		).toBe("agent-1");
	});

	it.each([
		["native", () => agentFixture({ id: "agent-1" }), () => mocks.nativeProps],
		["structured", structuredAgent, () => mocks.structuredProps],
	] as const)(
		"tells the %s pane to show its status card when the pane is too small to read",
		(_kind, agent, mountedProps) => {
			mocks.agent = agent();
			const size = Object.getOwnPropertyDescriptor(
				HTMLElement.prototype,
				"clientWidth",
			);
			const height = Object.getOwnPropertyDescriptor(
				HTMLElement.prototype,
				"clientHeight",
			);
			Object.defineProperty(HTMLElement.prototype, "clientWidth", {
				configurable: true,
				get: () => 240,
			});
			Object.defineProperty(HTMLElement.prototype, "clientHeight", {
				configurable: true,
				get: () => 600,
			});
			try {
				const panelProps = props();
				const view = render(<AgentPanel {...panelProps} />);
				expect(mountedProps()?.statusCard).toBe(true);
				// The card stays and says that the pane is refreshed.
				const finish = beginPaneActionProgress(panelProps.api.id, "rehost");
				view.rerender(<AgentPanel {...panelProps} />);
				expect(view.container.querySelector("[inert]")).not.toBeNull();
				expect(view.container.querySelector("[data-replaced]")).toBeNull();
				act(finish);
			} finally {
				if (size) Object.defineProperty(HTMLElement.prototype, "clientWidth", size);
				else Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
				if (height)
					Object.defineProperty(HTMLElement.prototype, "clientHeight", height);
				else Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
			}
		},
	);

	it("keeps a pane with no laid-out size on its live view", () => {
		mocks.agent = agentFixture({ id: "agent-1" });
		render(<AgentPanel {...props()} />);
		expect(mocks.nativeProps?.statusCard).toBe(false);
	});

	it("owns one history action lease across Native and Structured child replacement", async () => {
		mocks.agent = agentFixture({ id: "agent-1" });
		const rendered = render(<AgentPanel {...props()} />);
		const lease = mocks.nativeProps?.historyActionLease as AgentConversationHistoryActionLease;
		const pending = deferred<void>();
		let firstRun!: Promise<boolean>;
		act(() => {
			firstRun = lease.run({ kind: "fresh" }, () => pending.promise);
		});
		await waitFor(() => expect(lease.busy).toBe(true));

		mocks.agent = structuredAgent();
		rendered.rerender(<AgentPanel {...props()} />);
		expect(mocks.structuredProps?.historyActionLease).toBe(lease);
		const duplicate = vi.fn().mockResolvedValue(undefined);
		await expect(lease.run({ kind: "fresh" }, duplicate)).resolves.toBe(false);
		expect(duplicate).not.toHaveBeenCalled();

		await act(async () => pending.resolve());
		await expect(firstRun).resolves.toBe(true);
		await waitFor(() => expect(lease.busy).toBe(false));
	});

	it("does not promote a copied legacy agentId when the old pane ID has no locator", () => {
		render(<AgentPanel {...props("legacy-pane", { agentId: "agent-1" })} />);

		expect(mocks.useAgentPanelState).toHaveBeenCalledWith("", "legacy-pane");
		expect(screen.getByText(t("common.unavailable"))).toBeTruthy();
	});
});
