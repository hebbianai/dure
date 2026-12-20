import type { HmuxSessionSummary } from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	requestMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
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
	observeManagedControlPlane,
} from "@/lib/sessions/managed/managedControlPlaneObservation";
import {
	type AutomaticManagedRebootRecoveryCandidate,
	assessManagedRebootRecovery,
	automaticManagedRebootRecoveryCandidates,
	type ManagedRebootRecoveryAssessment,
} from "@/lib/sessions/managed/managedRebootRecovery";
import { runRebootRecoveryPass } from "@/lib/sessions/managed/managedRebootRecoveryTurn";
import {
	publishRestoreAllOffer,
	restoreAllOffer,
} from "@/lib/sessions/managed/managedRestoreAllOffer";
import { recoverPanesInTurn } from "@/lib/sessions/managed/recoverPanesInTurn";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";

const REBOOT_RECOVERY_PASS_MS = 5_000;
const REBOOT_RECOVERY_INITIAL_DELAY_MS = 2_000;
const REBOOT_RECOVERY_FAILURE_COOLDOWN_MS = 15_000;

function rebootRecoverySnapshot(sessions: readonly HmuxSessionSummary[]) {
	const state = useStore.getState();
	return {
		agents: state.agents,
		projects: state.projects,
		layouts: state.layouts,
		mounted: mountedDockviewEntries(),
		sessions,
	};
}

/** Every local Agent whose exact Host is gone, in every Space. */
export async function observeManagedRebootRecovery(): Promise<
	ManagedRebootRecoveryAssessment[] | undefined
> {
	const observation = await observeManagedControlPlane({ maxAgeMs: 0 });
	return observation
		? assessManagedRebootRecovery(rebootRecoverySnapshot(observation.sessions))
		: undefined;
}

export interface RebootRecoveryProgress {
	/** Set once a successor exists, so a later failure is not a failed restore. */
	replacement?: HmuxSessionSummary;
}

/** Restore one Agent whose Host is gone into its own pane and conversation.
 * A journaled restore is finished first; otherwise eligibility is recomputed
 * from a fresh exact observation at the destructive boundary. `scope` names
 * the Spaces whose panes may restore: the visible ones unattended, every
 * Space after an explicit Restore all. Resolves false when the Agent is no
 * longer eligible, and throws when the restore fails. */
export async function recoverRebootStaleManagedAgent(
	candidate: AutomaticManagedRebootRecoveryCandidate,
	scope: "visible" | "all",
	progress: RebootRecoveryProgress = {},
): Promise<boolean> {
	const reconciled = await reconcileManagedAgentRehost(
		candidate.agentId,
		candidate.panelId,
	);
	if (reconciled) {
		progress.replacement = reconciled.replacement;
		const committed = await commitReconciledManagedAgentRehostReceipt(
			reconciled,
			{ activate: false },
		);
		publishManagedAgentRehostProjection(committed.payload);
		return true;
	}

	const observation = await observeManagedControlPlane({ maxAgeMs: 0 });
	if (!observation) return false;
	const assessment = assessManagedRebootRecovery(
		rebootRecoverySnapshot(observation.sessions),
		scope === "visible" ? observation.visibleDesktopIds : undefined,
	).find(
		(current) =>
			current.outcome === "restorable" &&
			current.candidate.identity === candidate.identity,
	);
	if (assessment?.outcome !== "restorable") return false;
	const stillEligible = assessment.candidate;
	const inspection = await inspectDisconnectedManagedAgentRecovery(
		stillEligible.agentId,
		stillEligible.conversationId,
		stillEligible.panelId,
	);
	if (
		inspection.sourceLifecycle !== "unavailable" ||
		inspection.desktopId !== stillEligible.desktopId ||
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
	const cooldownUntil = new Map<string, number>();
	return async () => {
		const observation = await observeManagedControlPlane({
			maxAgeMs: MANAGED_OBSERVATION_SHARE_MS,
		});
		if (!observation) return false;
		const snapshot = rebootRecoverySnapshot(observation.sessions);
		// Background Spaces wait for an explicit Restore all; offer it here.
		publishRestoreAllOffer(
			restoreAllOffer(
				assessManagedRebootRecovery(snapshot),
				observation.visibleDesktopIds,
				snapshot.agents,
			),
		);
		const candidates = automaticManagedRebootRecoveryCandidates({
			...snapshot,
			visibleDesktopIds: observation.visibleDesktopIds,
		}).sort((left, right) => left.identity.localeCompare(right.identity));
		const now = Date.now();
		let changed = false;
		await recoverPanesInTurn(
			candidates.filter(
				({ identity }) => (cooldownUntil.get(identity) ?? 0) <= now,
			),
			"automatic_reboot_recovery",
			async (candidate, fail) => {
				const progress: RebootRecoveryProgress = {};
				try {
					if (
						await recoverRebootStaleManagedAgent(candidate, "visible", progress)
					) {
						cooldownUntil.delete(candidate.identity);
						changed = true;
					}
				} catch (error) {
					// A completed successor is not a failed recovery.
					if (!progress.replacement) fail("automatic_reboot_recovery_failed");
					cooldownUntil.set(
						candidate.identity,
						Date.now() + REBOOT_RECOVERY_FAILURE_COOLDOWN_MS,
					);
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
