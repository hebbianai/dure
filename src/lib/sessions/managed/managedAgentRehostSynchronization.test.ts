import { describe, expect, it } from "vitest";
import type { DureAgentRuntimeTransitionResultV1 } from "@/lib/ipc/dureAgentRuntime";
import type { ManagedAgentRehostSyncPayload } from "@/lib/sessions/managed/managedAgentRehostSyncContract";
import {
	applyCommittedManagedAgentRehostProjection,
	committedManagedAgentRehostPayload,
} from "@/lib/sessions/managed/managedAgentRehostSynchronization";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const routeAuthority = testDureBackendRouteAuthority(
	"backend-final",
	"generation-final",
);
const targetFence = stopFenceFixture({
	runnerPrincipal: "target-principal",
	runnerInstance: "target-runner",
	channelEpoch: "8",
	hostInstanceId: "target-host",
	terminalEpoch: "target-terminal",
});

function payload(
	patch: Partial<ManagedAgentRehostSyncPayload> = {},
): ManagedAgentRehostSyncPayload {
	return {
		schemaVersion: 2,
		operationId: "rehost-operation-1",
		launchKind: "fresh",
		sourcePermissionMode: "default",
		permissionMode: "default",
		agentId: "agent-1",
		agentName: "worker",
		projectId: "project-1",
		providerId: "codex",
		sourceBinding: managedBindingFixture({ sessionId: "session-source" }),
		sourceConversationId: null,
		cwd: "/repo/worktree",
		conversationId: null,
		desktopId: "desktop-1",
		panelId: "agent:agent-1",
		binding: managedBindingFixture({
			sessionId: "session-target",
			credentialId: "account-stale",
			credentialGeneration: 4,
			stopFence: targetFence,
		}),
		targetCredentialId: "account-stale",
		...patch,
	};
}

function backendReceipt(): DureAgentRuntimeTransitionResultV1 {
	return {
		agentId: "agent-1",
		providerId: "codex",
		interactionProfile: "native_cli",
		executionProfile: {
			kind: "credential_reference",
			reference_id: "account-final",
			credential_generation: "credential-generation-final",
		},
		providerConversationRef: "conversation-live",
		sessionId: "session-target",
		workspaceId: "workspace-1",
		launchIdempotencyKey: "create-target",
		stopFence: targetFence,
		backend: routeAuthority.backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		selectionRevision: 3,
		launchSelection: {
			model: null,
			effort: null,
			permissionMode: "default",
		},
	};
}

describe("managed Agent rehost synchronization projection", () => {
	it("materializes the Control Plane conversation and canonical credential", () => {
		const committed = committedManagedAgentRehostPayload(
			payload(),
			routeAuthority,
			backendReceipt(),
		);

		expect(committed).toMatchObject({
			backendRouteAuthority: routeAuthority,
			conversationId: "conversation-live",
			targetCredentialId: "account-final",
			binding: {
				credentialId: "account-final",
			},
		});
		expect(committed.binding).not.toHaveProperty("credentialGeneration");
	});

	it("preserves a legacy checkpoint binding while materializing its route", () => {
		const requested = payload({
			launchKind: "exact_resume",
			sourceConversationId: "conversation-1",
			conversationId: "conversation-1",
		});

		expect(
			committedManagedAgentRehostPayload(requested, routeAuthority, undefined),
		).toEqual({ ...requested, backendRouteAuthority: routeAuthority });
	});

	it("preserves exact-generation conversationIdentity when replaying an already-installed rehost projection (#3459)", () => {
		const identity = {
			schemaVersion: 1 as const,
			sessionId: "session-target",
			workspaceId: "workspace-1",
			...targetFence,
			revision: "2",
			observedThroughOutputSeq: "10",
			providerId: "codex" as const,
			conversationId: "conversation-1",
			source: "provider_event" as const,
		};
		const installedBinding = managedBindingFixture({
			sessionId: "session-target",
			workspaceId: "workspace-1",
			createIdempotencyKey: "create-target",
			stopFence: targetFence,
			conversationIdentity: identity,
		});
		const previous = useStore.getState();
		try {
			useStore.setState({
				agents: [
					agentFixture({
						id: "agent-1",
						name: "worker",
						projectId: "project-1",
						provider: "codex",
						sessionId: "session-target",
						conversationId: "conversation-1",
						conversationIdentity: {
							state: "ready",
							conversationId: "conversation-1",
						},
						runtimeBinding: installedBinding,
					}),
				],
			});
			const applied = applyCommittedManagedAgentRehostProjection(
				payload({
					launchKind: "exact_resume",
					sourceConversationId: "conversation-1",
					conversationId: "conversation-1",
					binding: managedBindingFixture({
						sessionId: "session-target",
						workspaceId: "workspace-1",
						createIdempotencyKey: "create-target",
						stopFence: targetFence,
					}),
					targetCredentialId: null,
				}),
			);
			expect(applied).toBe(true);
			const updated = useStore.getState().agents[0];
			expect(updated?.runtimeBinding?.runtime).toBe("hmux_managed_v1");
			if (updated?.runtimeBinding?.runtime === "hmux_managed_v1") {
				expect(updated.runtimeBinding.conversationIdentity).toEqual(identity);
			}
		} finally {
			useStore.setState(previous, true);
		}
	});
});
