import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	type AgentRuntimeLaunchPresentation,
	restartReadyAt,
} from "@/lib/agents/agentRuntimeLaunchPresentation";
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
	backendProfileId?: string,
): Promise<ManagedAgentRehostConvergenceReceipt | null> {
	const reconciliation = await reconcileManagedAgentRehost(agentId, panelId, backendProfileId);
	if (!reconciliation) return null;
	const committed =
		await commitReconciledManagedAgentRehostReceipt(reconciliation);
	publishManagedAgentRehostProjection(committed.payload);
	return { reconciliation, committed };
}

const finishing = new Set<string>();
const listeners = new Set<() => void>();

export function subscribeRestartProgress(listener: () => void) {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

export function restartInProgress(shown: AgentRuntimeLaunchPresentation) {
	return finishing.has(shown.ownerKey);
}

function recoveryBusy(error: unknown): boolean {
	// Tauri returns the local code directly and SSH wraps the broker's code.
	const message = error instanceof Error ? error.message : String(error);
	return (
		/^hmux_recovery_busy(?:$|:)/.test(message) ||
		(message.startsWith("hmux_remote_managed_rehost_refused:") &&
			message.includes("(hmux_recovery_busy):"))
	);
}

/** Like hmux rehost finish, reconcile only the operation the person saw.
 * Neither an absent intent nor a changed source permits a new launch. */
export async function finishManagedAgentRehost(
	agent: Agent,
	shown: AgentRuntimeLaunchPresentation,
	action: "restart" | "refresh" = "restart",
): Promise<"applied" | "pending" | "unchecked" | "changed"> {
	const held = shown.pendingNativeRehost;
	const binding = agent.runtimeBinding;
	const profileId = managedBackendProfileId(agent);
	if (
		held?.state !== "applying" ||
		binding?.runtime !== "hmux_managed_v1" ||
		!profileId
	)
		return "changed";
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
	if (!current()) return "changed";
	if (restartInProgress(shown)) return "pending";
	finishing.add(shown.ownerKey);
	for (const listener of listeners) listener();
	try {
		const client = createDureAgentRuntimeClient({ profileId });
		const read = async () => {
			const observed = await client.inspectExact(agentId, shown.routeAuthority);
			const source = current();
			if (!source || observed.state !== "stable") return "changed" as const;
			const { routeAuthority, pendingNativeRehost: pending } = observed;
			if (
				observed.interactionProfile !== "native_cli" ||
				observed.sessionId !== binding.sessionId ||
				observed.workspaceId !== binding.workspaceId
			) {
				projectAgentRuntimeTransition(agentId, observed, profileId);
				return "changed" as const;
			}
			if (routeAuthority.target.source !== binding.source)
				return "changed" as const;
			// Refresh can ask Hmux about this exact operation even when a
			// damaged record prevents the journal scan. Keep Restart cautious.
			if (pending?.state === "unavailable")
				return action === "refresh" ? held : ("unchecked" as const);
			recordTerminalObservation(source, profileId, observed);
			if (pending?.operationId !== operationId) return "changed" as const;
			return pending;
		};
		const pending = await read();
		if (typeof pending === "string") return pending;
		if (
			action === "restart" &&
			Date.now() < restartReadyAt(shown, pending.startedAtMs)
		)
			return "pending";
		const { routeAuthority } = shown;
		const identity = {
			operationId,
			sourceSessionId: binding.sessionId,
			sourceWorkspaceId: binding.workspaceId,
		};
		try {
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
				if (!current()) return "changed";
				const receipt = await remoteHmuxManagedRehostReconcile({
					...identity,
					target: planRemoteHmuxCatalogTarget(sshHosts, host.id, trust),
					bridgeNonce: binding.commandBridgeNonce,
				});
				if (!receipt)
					throw new Error("remote_hmux_managed_rehost_receipt_invalid");
			}
		} catch (error) {
			if (!recoveryBusy(error)) throw error;
			const latest = await read().catch(() => "unchecked" as const);
			return typeof latest === "string" ? latest : "pending";
		}
		const result = await client.reconcileNativeRehost({
			agentId,
			routeAuthority,
			...identity,
		});
		if (current()) projectAgentRuntimeTransition(agentId, result, profileId);
		return "applied";
	} catch (error) {
		refreshAfterFailedRehost(agent);
		throw error;
	} finally {
		finishing.delete(shown.ownerKey);
		for (const listener of listeners) listener();
	}
}
