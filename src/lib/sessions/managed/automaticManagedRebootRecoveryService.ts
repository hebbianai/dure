import type { HmuxSessionSummary } from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	requestMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { inspectAgentWorktree } from "@/lib/sessions/managed/agentWorktreeInspection";
import { earlierHostLosses } from "@/lib/sessions/managed/earlierHostLosses";
import {
	executeUnavailableManagedAgentRecovery,
	inspectDisconnectedManagedAgentRecovery,
	managedAgentRehostSyncPayload,
	reconcileManagedAgentRehost,
} from "@/lib/sessions/managed/managedAgentRehost";
import { publishManagedAgentRehostProjection } from "@/lib/sessions/managed/managedAgentRehostPublication";
import {
	commitManagedAgentRehostReceipt,
	commitReconciledManagedAgentRehostReceipt,
} from "@/lib/sessions/managed/managedAgentRehostSynchronization";
import {
	MANAGED_OBSERVATION_SHARE_MS,
	type ManagedControlPlaneObservation,
	observeManagedControlPlane,
} from "@/lib/sessions/managed/managedControlPlaneObservation";
import {
	type AutomaticManagedRebootRecoveryCandidate,
	automaticManagedRebootRecoveryCandidates,
} from "@/lib/sessions/managed/managedRebootRecovery";
import { runRebootRecoveryPass } from "@/lib/sessions/managed/managedRebootRecoveryTurn";
import { recoverInTurn } from "@/lib/sessions/managed/recoverPanesInTurn";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";

const REBOOT_RECOVERY_PASS_MS = 5_000;
const REBOOT_RECOVERY_INITIAL_DELAY_MS = 2_000;
const REBOOT_RECOVERY_RETRY_MS = 15_000;
const REBOOT_RECOVERY_MAX_RETRY_MS = 5 * 60_000;

function rebootRecoveryCandidates(observation: ManagedControlPlaneObservation) {
	const state = useStore.getState();
	return automaticManagedRebootRecoveryCandidates({
		agents: state.agents,
		projects: state.projects,
		layouts: state.layouts,
		mounted: mountedDockviewEntries(),
		earlierLosses: earlierHostLosses(state.agents, observation.sessions),
		...observation,
	});
}

interface RebootRecoveryProgress {
	/** Set once a successor exists, so a later failure is not a failed restore. */
	replacement?: HmuxSessionSummary;
}

/** Restore one Agent whose Host is gone into its own conversation. A journaled
 * restore is finished first; otherwise eligibility is recomputed from a fresh
 * exact observation at the destructive boundary. No pane is looked up or
 * opened: panes follow their Agent, and one without a pane goes on in Work.
 * Resolves undefined when nothing was tried, because Dure is hidden or the
 * Agent is no longer eligible, false when the inspection turned the Agent
 * down, and throws when the restore fails. */
async function recoverRebootStaleManagedAgent(
	candidate: AutomaticManagedRebootRecoveryCandidate,
	progress: RebootRecoveryProgress,
): Promise<boolean | undefined> {
	const reconciled = await reconcileManagedAgentRehost(candidate.agentId);
	if (reconciled) {
		progress.replacement = reconciled.replacement;
		const committed = await commitReconciledManagedAgentRehostReceipt(
			{
				...reconciled,
				payload: { ...reconciled.payload, sourcePaneState: "absent" },
			},
			{ activate: false },
		);
		publishManagedAgentRehostProjection(committed.payload);
		return true;
	}

	const observation = await observeManagedControlPlane({ maxAgeMs: 0 });
	const stillEligible =
		observation &&
		rebootRecoveryCandidates(observation).find(
			(current) => current.identity === candidate.identity,
		);
	if (!stillEligible) return undefined;
	const inspection = await inspectDisconnectedManagedAgentRecovery(
		stillEligible.agentId,
		stillEligible.conversationId,
		null,
	);
	if (
		inspection.sourceLifecycle !== "unavailable" ||
		inspection.sourceBinding.sessionId !==
			useStore
				.getState()
				.agents.find((agent) => agent.id === stillEligible.agentId)?.sessionId
	) {
		return false;
	}
	const execution = await executeUnavailableManagedAgentRecovery(inspection, {
		requireSocketOwnerAbsent: stillEligible.requireSocketOwnerAbsent,
	});
	progress.replacement = execution.recovery.replacement;
	const payload = managedAgentRehostSyncPayload(inspection, execution);
	useStore.getState().setHmuxSessionMetadata(execution.recovery.replacement);
	const committed = await commitManagedAgentRehostReceipt(payload, {
		activate: false,
	});
	if (!committed) {
		throw new Error("automatic_managed_reboot_commit_deferred");
	}
	publishManagedAgentRehostProjection(committed.payload);
	return true;
}

function createAutomaticManagedRebootConvergence(): () => Promise<boolean> {
	const retries = new Map<string, { atMs: number; waitMs: number }>();
	/** Each failed try doubles the wait before the next. */
	const retryLater = (identity: string) => {
		const waitMs = Math.min(
			(retries.get(identity)?.waitMs ?? REBOOT_RECOVERY_RETRY_MS / 2) * 2,
			REBOOT_RECOVERY_MAX_RETRY_MS,
		);
		retries.set(identity, { atMs: Date.now() + waitMs, waitMs });
	};
	return async () => {
		const observation = await observeManagedControlPlane({
			maxAgeMs: MANAGED_OBSERVATION_SHARE_MS,
		});
		if (!observation) return false;
		const now = Date.now();
		let changed = false;
		// One at a time, however many were running before the restart.
		await recoverInTurn(
			rebootRecoveryCandidates(observation).filter(
				({ identity }) => (retries.get(identity)?.atMs ?? 0) <= now,
			),
			"automatic_reboot_recovery",
			async (candidate, fail) => {
				const progress: RebootRecoveryProgress = {};
				try {
					if ((await inspectAgentWorktree(candidate.agentId)) === "missing") {
						fail("worktree_missing");
						retryLater(candidate.identity);
					} else {
						const recovered = await recoverRebootStaleManagedAgent(
							candidate,
							progress,
						);
						if (recovered) {
							retries.delete(candidate.identity);
							changed = true;
						} else if (recovered === false) {
							retryLater(candidate.identity);
						}
					}
				} catch (error) {
					retryLater(candidate.identity);
					// A completed successor is not a failed recovery.
					if (!progress.replacement) fail("automatic_reboot_recovery_failed");
					console.warn("[automatic managed reboot recovery]", {
						error,
						phase: progress.replacement ? "synchronization" : "replacement",
						replacementSessionId: progress.replacement?.sessionId,
						agentId: candidate.agentId,
						identity: candidate.identity,
					});
				}
				return progress.replacement !== undefined;
			},
		);
		return changed;
	};
}

/** Main-window-only service. All eligibility is recomputed from fresh exact
 * Host session observations and fresh workspace-window leases again at the
 * destructive boundary. */
export function installAutomaticManagedRebootRecoveryService(): () => void {
	const converge = createAutomaticManagedRebootConvergence();
	let disposed = false;
	const runPass = () => {
		if (disposed || document.visibilityState === "hidden") return;
		void runRebootRecoveryPass(converge);
	};
	const interval = setMaintenanceLaneInterval(
		runPass,
		REBOOT_RECOVERY_PASS_MS,
		"managed-rehost-pass",
	);
	const wake = () => requestMaintenanceLaneInterval(interval);
	const initial = window.setTimeout(wake, REBOOT_RECOVERY_INITIAL_DELAY_MS);
	const unsubscribeStore = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.agentActivity !== previous.agentActivity ||
			state.activeDesktopId !== previous.activeDesktopId
		) {
			wake();
		}
	});
	window.addEventListener("focus", wake);
	document.addEventListener("visibilitychange", wake);
	return () => {
		disposed = true;
		window.clearTimeout(initial);
		clearMaintenanceLaneInterval(interval);
		unsubscribeStore();
		window.removeEventListener("focus", wake);
		document.removeEventListener("visibilitychange", wake);
	};
}
