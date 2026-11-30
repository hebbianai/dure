import type {
	HmuxManagedCreateReceipt,
	HmuxRecoveryExecutionReceipt,
} from "@/lib/ipc";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { fnv1a32Hex } from "@/lib/platform/hash";
import { ManagedRecoveryRefusedError } from "@/lib/sessions/managed/managedAgentRuntimeErrors";
import type { Agent, AgentRuntimeBindingV1, Provider } from "@/types";

export type LocalManagedBinding = Extract<
	AgentRuntimeBindingV1,
	{ runtime: "hmux_managed_v1"; source: "local" }
>;

export interface ManagedAgentRecoveryResult {
	providerId?: Provider;
	permissionMode: "default" | "bypass_approvals";
	conversationId: string;
	createIdempotencyKey: string;
	credentialId?: string;
	/** Exact pre-stop Dure route, carried in-process or recovered from the
	 * route-bound Hmux operation id after restart. */
	backendRouteAuthority?: DureBackendRouteAuthorityV1;
	replacement: HmuxManagedCreateReceipt["session"];
	receipt: HmuxRecoveryExecutionReceipt;
}

export interface ManagedRecoveryIdentity {
	recoveryId: string;
}

export function shortManagedRuntimeDigest(value: string): string {
	return fnv1a32Hex(value);
}

export function managedBinding(agent: Agent): LocalManagedBinding {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.source !== "local") {
		throw new Error("agent is not bound to a local managed Hmux runtime");
	}
	return binding;
}

export function managedRecoveryIdentity(
	binding: Pick<LocalManagedBinding, "workspaceId" | "sessionId">,
): ManagedRecoveryIdentity {
	const recoverySeed = [
		"managed-recovery-v3",
		"replace_ai_provider_with_explicit_conversation",
		binding.workspaceId,
		binding.sessionId,
	].join("\0");
	const recoverySuffix =
		shortManagedRuntimeDigest(recoverySeed) +
		shortManagedRuntimeDigest(`hmux-recovery\0${recoverySeed}`);
	const recoveryId = `recovery_${recoverySuffix}`;
	return { recoveryId };
}

/** The Agent a completed recovery leaves behind: the replacement session and
 * its durable stop fence, with every predecessor-only identity and credential
 * generation cleared. A replacement without its stop fence is refused. */
export function managedRecoverySuccessorAgent(
	agent: Agent,
	completed: ManagedAgentRecoveryResult,
): Agent {
	const binding = managedBinding(agent);
	const stopFence = completed.replacement.stopFence;
	if (!stopFence) {
		throw new ManagedRecoveryRefusedError(
			"managed_rehost_successor_fence_missing",
		);
	}
	const {
		conversationIdentity: _conversationIdentity,
		credentialGeneration: _credentialGeneration,
		credentialId: _credentialId,
		...successorBinding
	} = binding;
	return {
		...agent,
		provider: completed.providerId ?? agent.provider,
		sessionId: completed.replacement.sessionId,
		conversationId: completed.conversationId,
		conversationIdentity: undefined,
		accountId: completed.credentialId ?? null,
		credentialId: completed.credentialId,
		skipPermissions: completed.permissionMode === "bypass_approvals",
		started: true,
		pendingCmd: undefined,
		runtimeBinding: {
			...successorBinding,
			sessionId: completed.replacement.sessionId,
			createIdempotencyKey: completed.createIdempotencyKey,
			stopFence,
			...(completed.credentialId
				? { credentialId: completed.credentialId }
				: {}),
		},
	};
}
