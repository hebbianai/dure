import { describe, expect, it } from "vitest";
import type { ManagedAgentRecoveryResult } from "@/lib/sessions/managed/managedAgentRuntimeState";
import {
	managedBinding,
	managedRecoveryIdentity,
	managedRecoverySuccessorAgent,
} from "@/lib/sessions/managed/managedAgentRuntimeState";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent, HmuxManagedStopFenceV1 } from "@/types";

const sourceFence: HmuxManagedStopFenceV1 = stopFenceFixture({
	runnerPrincipal: "principal-old",
	runnerInstance: "runner-old",
	hostInstanceId: "host-old",
	terminalEpoch: "terminal-old",
});

function agent(patch: Partial<Agent> = {}): Agent {
	return agentFixture({
		id: "agent-1",
		name: "codex-1",
		worktreePath: "/repo/worktree",
		branch: "agent/codex-1",
		sessionId: "session-old",
		started: true,
		pendingCmd: "codex resume old",
		runtimeBinding: managedBindingFixture({
			sessionId: "session-old",
			workspaceId: "workspace-1",
			createIdempotencyKey: "create-old",
			stopFence: sourceFence,
			conversationIdentity: {
				schemaVersion: 1,
				sessionId: "session-old",
				workspaceId: "workspace-1",
				runnerPrincipal: sourceFence.runnerPrincipal,
				runnerInstance: sourceFence.runnerInstance,
				channelEpoch: sourceFence.channelEpoch,
				hostInstanceId: sourceFence.hostInstanceId,
				terminalEpoch: sourceFence.terminalEpoch,
				revision: "3",
				observedThroughOutputSeq: "8",
				providerId: "codex",
				conversationId: "conversation-1",
				source: "provider_event",
			},
		}),
		...patch,
	});
}

function recoveryResult(
	stopFence: HmuxManagedStopFenceV1 | null = stopFenceFixture({
		runnerPrincipal: "principal-new",
		runnerInstance: "runner-new",
		channelEpoch: "8",
		hostInstanceId: "host-new",
		terminalEpoch: "terminal-new",
	}),
): ManagedAgentRecoveryResult {
	return {
		providerId: "codex",
		permissionMode: "default",
		conversationId: "conversation-1",
		createIdempotencyKey: "create-new",
		replacement: {
			sessionId: "session-new",
			workspaceId: "workspace-1",
			sessionClass: "managed",
			lifecycle: "ready",
			terminalEpoch: "terminal-new",
			stopFence: stopFence ?? undefined,
			outputSeq: "0",
			capabilities: [],
		},
		receipt: {
			sourceSessionId: "session-old",
			action: "replace_ai_provider_with_explicit_conversation",
			outcome: "replaced",
			replayed: false,
			replacementSession: undefined,
		},
	};
}

describe("managed agent runtime state", () => {
	it("derives one recovery operation from the source session and workspace", () => {
		const source = agent();
		const fenced = managedBinding(source);
		const first = managedRecoveryIdentity(fenced);
		expect(managedRecoveryIdentity(fenced)).toEqual(first);

		const legacy = managedBinding(
			agent({ runtimeBinding: { ...fenced, stopFence: undefined } }),
		);
		expect(managedRecoveryIdentity(legacy)).toEqual(first);
		const changedFence = {
			...fenced,
			stopFence: { ...sourceFence, terminalEpoch: "changed" },
		};
		expect(managedRecoveryIdentity(changedFence)).toEqual(first);
		expect(first.recoveryId).toMatch(/^recovery_[0-9a-f]{16}$/);
		expect(first).toEqual({ recoveryId: first.recoveryId });
	});

	it("projects the fenced successor and clears predecessor-only state", () => {
		const source = agent({
			skipPermissions: true,
			credentialId: "credential-old",
			runtimeBinding: managedBindingFixture({
				...managedBinding(agent()),
				credentialId: "credential-old",
				credentialGeneration: 7,
			}),
		});
		const result = recoveryResult();
		const successor = managedRecoverySuccessorAgent(source, result);

		expect(successor).toMatchObject({
			id: "agent-1",
			provider: "codex",
			sessionId: "session-new",
			conversationId: "conversation-1",
			conversationIdentity: undefined,
			accountId: null,
			credentialId: undefined,
			skipPermissions: false,
			started: true,
			pendingCmd: undefined,
			runtimeBinding: {
				sessionId: "session-new",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-new",
				stopFence: result.replacement.stopFence,
			},
		});
		const successorBinding = managedBinding(successor);
		expect(successorBinding.conversationIdentity).toBeUndefined();
		expect(successorBinding.credentialGeneration).toBeUndefined();
		expect(successorBinding.credentialId).toBeUndefined();

		const bypassed = managedRecoverySuccessorAgent(source, {
			...result,
			permissionMode: "bypass_approvals",
			credentialId: "credential-new",
		});
		expect(bypassed).toMatchObject({
			skipPermissions: true,
			accountId: "credential-new",
			credentialId: "credential-new",
		});
		expect(managedBinding(bypassed).credentialId).toBe("credential-new");
	});

	it("refuses a successor without its durable stop fence", () => {
		const source = agent();
		expect(() =>
			managedRecoverySuccessorAgent(source, recoveryResult(null)),
		).toThrow("managed_rehost_successor_fence_missing");
	});

	it("refuses non-local-managed agents", () => {
		expect(() =>
			managedBinding(
				agent({
					runtimeBinding: {
						schemaVersion: 1,
						runtime: "legacy_session_v1",
						source: "local",
						hostId: "local",
						sessionId: "legacy",
					} as unknown as Agent["runtimeBinding"],
				}),
			),
		).toThrow("agent is not bound to a local managed Hmux runtime");
	});
});
