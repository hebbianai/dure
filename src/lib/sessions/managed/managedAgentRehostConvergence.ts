import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { projectAgentRuntimeTransition } from "@/lib/agents/agentRuntimeStoreProjector";
import {
	recordTerminalObservation,
	refreshAfterFailedRehost,
} from "@/lib/agents/terminalLaunchPresentation";
import { planRemoteHmuxCatalogTarget } from "@/lib/hmux/remote/remoteHmuxBroker";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { resolveExactDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import { hmux } from "@/lib/ipc/hmux";
import {
	remoteHmuxKnownHostTrust,
	remoteHmuxManagedRehostReconcile,
} from "@/lib/ipc/sessions";
import { reconcileManagedAgentRehost } from "@/lib/sessions/managed/managedAgentRehost";
import { publishManagedAgentRehostProjection } from "@/lib/sessions/managed/managedAgentRehostPublication";
import type { ReconciledManagedAgentRehost } from "@/lib/sessions/managed/managedAgentRehostReconciliationTypes";
import {
	commitReconciledManagedAgentRehostReceipt,
	type ManagedAgentRehostCommitReceipt,
} from "@/lib/sessions/managed/managedAgentRehostSynchronization";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export interface ManagedAgentRehostConvergenceReceipt {
	readonly reconciliation: ReconciledManagedAgentRehost;
	readonly committed: ManagedAgentRehostCommitReceipt;
}

/** Converge an already-durable Hmux successor through backend and frontend
 * authority before another explicit runtime action observes its source. */
export async function convergeManagedAgentRehost(
	agentId: string,
	panelId?: string,
): Promise<ManagedAgentRehostConvergenceReceipt | null> {
	const reconciliation = await reconcileManagedAgentRehost(agentId, panelId);
	if (!reconciliation) return null;
	const committed =
		await commitReconciledManagedAgentRehostReceipt(reconciliation);
	publishManagedAgentRehostProjection(committed.payload);
	return { reconciliation, committed };
}

export const REHOST_GRACE_MS = 30_000;
const finishing = new Set<string>();

/** Like hmux rehost finish, reconcile only the operation the person saw.
 * Neither an absent intent nor a changed source permits a new launch. */
export async function finishManagedAgentRehost(
	agent: Agent,
	shown: AgentRuntimeLaunchPresentation,
): Promise<void> {
	const held = shown.pendingNativeRehost;
	const binding = agent.runtimeBinding;
	const profileId = managedBackendProfileId(agent);
	if (
		held?.state !== "applying" ||
		binding?.runtime !== "hmux_managed_v1" ||
		!profileId
	)
		return;
	const agentId = agent.id;
	const { operationId } = held;
	const current = () =>
		useStore
			.getState()
			.agents.find(
				(one) =>
					one.id === agentId &&
					agentRuntimePresentationOwnerKey(one) === shown.ownerKey,
			);
	if (finishing.has(shown.ownerKey) || !current()) return;
	finishing.add(shown.ownerKey);
	try {
		const client = createDureAgentRuntimeClient({ profileId });
		const observed = await client.inspectExact(agentId, shown.routeAuthority);
		const source = current();
		if (!source || observed.state !== "stable") return;
		const { routeAuthority, pendingNativeRehost: pending } = observed;
		if (
			observed.interactionProfile !== "native_cli" ||
			observed.sessionId !== binding.sessionId ||
			observed.workspaceId !== binding.workspaceId
		) {
			projectAgentRuntimeTransition(agentId, observed, profileId);
			return;
		}
		recordTerminalObservation(source, profileId, observed);
		if (
			pending?.state !== "applying" ||
			pending.operationId !== operationId ||
			(pending.startedAtMs !== undefined &&
				Date.now() < pending.startedAtMs + REHOST_GRACE_MS) ||
			routeAuthority.target.source !== binding.source
		)
			return;

		const identity = {
			operationId,
			sourceSessionId: binding.sessionId,
			sourceWorkspaceId: binding.workspaceId,
		};
		if (binding.source === "local") {
			const receipt = await hmux.reconcileManagedRecovery({
				recoveryId: operationId,
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
			});
			if (
				receipt?.outcome !== "replaced" ||
				receipt.operationId !== operationId ||
				receipt.sourceSessionId !== binding.sessionId
			) {
				throw new Error("managed_recovery_identity_mismatch");
			}
		} else {
			const { sshHosts } = useStore.getState();
			const host = resolveExactDureBackendSshHost(
				routeAuthority,
				binding.hostId,
				sshHosts,
				(code) => {
					throw new Error(code);
				},
			);
			const trust = await remoteHmuxKnownHostTrust(host);
			if (!current()) return;
			const receipt = await remoteHmuxManagedRehostReconcile({
				...identity,
				target: planRemoteHmuxCatalogTarget(sshHosts, host.id, trust),
				bridgeNonce: binding.commandBridgeNonce,
			});
			if (!receipt)
				throw new Error("remote_hmux_managed_rehost_receipt_invalid");
		}
		const result = await client.reconcileNativeRehost({
			agentId,
			routeAuthority,
			...identity,
		});
		if (current()) projectAgentRuntimeTransition(agentId, result, profileId);
	} catch (error) {
		refreshAfterFailedRehost(agent);
		throw error;
	} finally {
		finishing.delete(shown.ownerKey);
	}
}
