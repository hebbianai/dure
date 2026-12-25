import { beforeEach, describe, expect, it, vi } from "vitest";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { DeferredCredentialSwitchIntentV1, Project } from "@/types";
import { withManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import {
	cancelPendingLaunchSelectionChange,
	pendingLaunchSelectionChange,
	requestAgentLaunchSelectionChange,
} from "./agentRuntimeLaunchSelectionChange";
import type {
	AgentRuntimeTransitionObserver,
	AgentRuntimeTransitionRequest,
} from "./agentRuntimeTransitionAction";

const mocks = vi.hoisted(() => ({ transition: vi.fn(), schedule: vi.fn() }));
vi.mock("./agentRuntimeTransitionAction", () => ({
	transitionAgentRuntime: mocks.transition,
}));
vi.mock(
	"@/lib/sessions/credentials/deferredCredentialSwitchRuntime",
	async (importOriginal) => ({
		...(await importOriginal<
			typeof import("@/lib/sessions/credentials/deferredCredentialSwitchRuntime")
		>()),
		scheduleBusyAgentCredentialSwitch: mocks.schedule,
	}),
);

const selection = {
	model: "gpt-6-astra",
	effort: "high",
	permissionMode: "default" as const,
};
const pending: DeferredCredentialSwitchIntentV1 = {
	schemaVersion: 1,
	requestId: "pending-1",
	sourceSessionId: "session-1",
	sourceWorkspaceId: "workspace-1",
	sourceConversationId: "conversation-1",
	sourceCredentialId: null,
	sourceCreateIdempotencyKey: "create-1",
	sourceCredentialGeneration: null,
	sourceTerminalEpoch: "terminal-1",
	sourceSelectionRevision: 7,
	baselineRuntimeRevision: "2",
	baselineTurnCompletedCount: "0",
	panelId: "agent:agent-1",
	requestedAtMs: 1,
	targetCredentialId: "account-1",
	targetCredentialDirectory: "/account-1",
	targetLaunchSelection: { ...selection, permissionMode: "skip_permissions" },
};
const request = () =>
	requestAgentLaunchSelectionChange({
		agentId: "agent-1",
		panelId: "agent:agent-1",
		update: (source) => ({ ...source, effort: "xhigh" }),
	});
beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		agents: [
			managedAgentFixture({
				conversationId: "conversation-1",
				pendingCredentialSwitch: { ...pending },
			}),
		],
		accounts: [
			{
				id: "account-1",
				provider: "codex",
				name: "Account",
				dir: "/account-1",
			},
		],
		sessionAgentRuntimeState: {},
	});
});

describe("pending runtime setting edits", () => {
	it.each([false, true])(
		"combines a later effort edit with the pending account (legacy: %s)",
		async (legacy) => {
			if (legacy)
				useStore.setState((state) => ({
					agents: state.agents.map((agent) => ({
						...agent,
						pendingCredentialSwitch: {
							...pending,
							sourceSelectionRevision: undefined,
							targetLaunchSelection: undefined,
						},
					})),
				}));
			mocks.transition.mockImplementation(
				async (
					input: AgentRuntimeTransitionRequest,
					observer: AgentRuntimeTransitionObserver,
				) => {
					observer.onSourceProjection?.({ selectionRevision: 7 } as never);
					expect(input.expectedSourceRevision).toBe(legacy ? undefined : 7);
					expect(input.credentialAction).toEqual({
						targetCredentialId: "account-1",
					});
					input.beforeTransition?.();
					return {
						selectionRevision: 8,
						providerConversationRef: "conversation-1",
						launchSelection: input.targetLaunchSelectionUpdate?.(selection),
					};
				},
			);
			expect(await request()).toMatchObject({
				outcome: "applied",
				value: {
					conversationId: "conversation-1",
					settings: {
						model: "gpt-6-astra",
						effort: "xhigh",
						permissionMode: legacy ? "default" : "skip_permissions",
					},
				},
			});
			expect(
				useStore.getState().agents[0].pendingCredentialSwitch,
			).toBeUndefined();
		},
	);
	it.each(["cancel", "replace"])(
		"refuses the prepared change if the queued request is %s before dispatch",
		async (action) => {
			let committed = false;
			mocks.transition.mockImplementation(
				async (
					input: AgentRuntimeTransitionRequest,
					observer: AgentRuntimeTransitionObserver,
				) => {
					observer.onSourceProjection?.({ selectionRevision: 7 } as never);
					input.targetLaunchSelectionUpdate?.(selection);
					useStore.setState((state) => ({
						agents: state.agents.map((agent) => ({
							...agent,
							pendingCredentialSwitch:
								action === "cancel"
									? undefined
									: { ...pending, requestId: "pending-new" },
						})),
					}));
					input.beforeTransition?.();
					committed = true;
				},
			);
			await expect(request()).rejects.toThrow(
				"client_agent_runtime_transition_conflict",
			);
			expect(committed).toBe(false);
			expect(
				useStore.getState().agents[0].pendingCredentialSwitch?.requestId,
			).toBe(action === "cancel" ? undefined : "pending-new");
		},
	);
	it("does not merge settings from a different source revision", async () => {
		mocks.transition.mockImplementation(
			async (
				input: AgentRuntimeTransitionRequest,
				observer: AgentRuntimeTransitionObserver,
			) => {
				observer.onSourceProjection?.({ selectionRevision: 8 } as never);
				input.targetLaunchSelectionUpdate?.(selection);
			},
		);
		await expect(request()).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(
			useStore.getState().agents[0].pendingCredentialSwitch?.requestId,
		).toBe("pending-1");
	});
});

describe("the settings change kept for a working agent", () => {
	const keptRequest = () =>
		useStore.getState().agents[0].pendingCredentialSwitch?.requestId;

	it("is read in one place: its request, its selection and why it was not applied", () => {
		expect(pendingLaunchSelectionChange(undefined)).toBeUndefined();
		expect(pendingLaunchSelectionChange({})).toBeUndefined();
		expect(
			pendingLaunchSelectionChange({
				pendingCredentialSwitch: { ...pending, lastError: "not_applied" },
			}),
		).toEqual({
			requestId: "pending-1",
			selection: pending.targetLaunchSelection,
			error: "not_applied",
		});
	});

	it("is not an account switch that waits alone", () => {
		expect(
			pendingLaunchSelectionChange({
				pendingCredentialSwitch: {
					...pending,
					targetLaunchSelection: undefined,
				},
			}),
		).toBeUndefined();
	});

	it("is dropped whole by its own request, and never while it is being applied", async () => {
		expect(cancelPendingLaunchSelectionChange("agent-1", "another")).toBe(
			false,
		);
		await withManagedCredentialSwitchTransition("agent-1", async () => {
			expect(cancelPendingLaunchSelectionChange("agent-1", "pending-1")).toBe(
				false,
			);
		});
		expect(keptRequest()).toBe("pending-1");
		expect(cancelPendingLaunchSelectionChange("agent-1", "pending-1")).toBe(
			true,
		);
		expect(keptRequest()).toBeUndefined();
	});
});

describe("a surface that names the agent's backend", () => {
	const localProject: Project = {
		id: "project-1",
		name: "dure",
		kind: "local",
		path: "/repo",
		isRepo: true,
	};
	const serverProject: Project = {
		id: "project-2",
		name: "dure-server",
		kind: "ssh",
		sshHostId: "ssh-dev",
		path: "/srv/repo",
		isRepo: true,
	};
	const onThisComputer = managedAgentFixture({
		conversationId: "conversation-1",
		runtimeBinding: managedBindingFixture({ backendProfileId: "local" }),
	});
	const onServer = agentFixture({
		projectId: serverProject.id,
		sessionId: "session-2",
		conversationId: "conversation-2",
		started: true,
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "ssh-dev",
			backendProfileId: "ssh-dev",
			sessionId: "session-2",
			workspaceId: "workspace-2",
			createIdempotencyKey: "create-2",
			commandBridgeNonce: "nonce-2",
		},
	});
	const authority = testDureBackendRouteAuthority("local", "gen-local");
	const picked = { ...selection, model: "gpt-6-nova" };
	const ask = (backendProfileId: string) =>
		requestAgentLaunchSelectionChange({
			agentId: "agent-1",
			backendProfileId,
			expectedRouteAuthority: authority,
			panelId: "agent:agent-1",
			update: (source) => ({ ...source, model: "gpt-6-nova" }),
		});
	/** The backend refuses a working agent's change before admission. */
	const refuseAsWorking = () =>
		mocks.transition.mockImplementation(
			async (
				input: AgentRuntimeTransitionRequest,
				observer: AgentRuntimeTransitionObserver,
			) => {
				observer.onSourceProjection?.({ selectionRevision: 7 } as never);
				input.targetLaunchSelectionUpdate?.(selection);
				throw new DureAgentRuntimeSourceActiveError(
					new DureBackendRequestError("agent_runtime_source_busy", "busy", {
						kind: "operation",
						disposition: "terminal",
					}),
					7,
				);
			},
		);

	it("sends the change to that backend, over the route the surface read", async () => {
		useStore.setState({ projects: [localProject], agents: [onThisComputer] });
		mocks.transition.mockImplementation(
			async (
				input: AgentRuntimeTransitionRequest,
				observer: AgentRuntimeTransitionObserver,
			) => {
				observer.onSourceProjection?.({ selectionRevision: 7 } as never);
				return {
					selectionRevision: 8,
					providerConversationRef: "conversation-1",
					launchSelection: input.targetLaunchSelectionUpdate?.(selection),
				};
			},
		);
		expect(await ask("local")).toMatchObject({
			outcome: "applied",
			value: { settings: picked },
		});
		expect(mocks.transition.mock.calls[0][0]).toMatchObject({
			agentId: "agent-1",
			backendProfileId: "local",
			expectedRouteAuthority: authority,
			targetInteractionProfile: "preserve",
		});
	});

	it("keeps a working agent's change in this computer's queue", async () => {
		useStore.setState({ projects: [localProject], agents: [onThisComputer] });
		refuseAsWorking();
		mocks.schedule.mockResolvedValue({
			kind: "scheduled",
			conversationId: "conversation-1",
		});
		expect(await ask("local")).toEqual({
			outcome: "pending",
			value: { conversationId: "conversation-1", settings: picked },
		});
		expect(mocks.schedule).toHaveBeenCalledWith(
			"agent-1",
			null,
			"agent:agent-1",
			7,
			expect.objectContaining({
				selection: picked,
				conversationId: "conversation-1",
			}),
		);
	});

	it("never queues a server's agent, or an ID two computers' agents share", async () => {
		refuseAsWorking();
		useStore.setState({
			projects: [localProject, serverProject],
			agents: [onServer],
		});
		await expect(ask("ssh-dev")).rejects.toBeInstanceOf(
			DureAgentRuntimeSourceActiveError,
		);
		useStore.setState({ agents: [onThisComputer, onServer] });
		await expect(ask("ssh-dev")).rejects.toBeInstanceOf(
			DureAgentRuntimeSourceActiveError,
		);
		await expect(ask("local")).rejects.toBeInstanceOf(
			DureAgentRuntimeSourceActiveError,
		);
		expect(mocks.schedule).not.toHaveBeenCalled();
	});
});
