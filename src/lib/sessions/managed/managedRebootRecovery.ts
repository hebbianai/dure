import { providerSupportsExplicitResume } from "@/lib/agents/providers";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { isHmuxLocalShellBinding } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import type { HmuxSessionSummary } from "@/lib/ipc";
import { savedForBackend } from "@/lib/sessions/credentials/deferredCredentialSwitch";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	type NamedProviders,
	sessionHasAgent,
} from "@/lib/sessions/runtime/runningProvider";
import type { PaneLocation } from "@/lib/sessions/managed/recoverPanesInTurn";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import {
	type HmuxStandalonePaneBindingV1,
	isTerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import type { Agent, Project } from "@/types";

export interface ManagedSessionIdentity {
	sessionId: string;
	workspaceId: string;
}

function findRebootStaleSource(
	sessions: readonly HmuxSessionSummary[],
	identity: ManagedSessionIdentity,
	sessionClass: "managed" | "standalone",
): HmuxSessionSummary | undefined {
	return sessions.find(
		(session) =>
			session.sessionId === identity.sessionId &&
			session.workspaceId === identity.workspaceId &&
			session.sessionClass === sessionClass &&
			session.manifestLifecycle === "ready" &&
			session.lifecycle === "unavailable" &&
			session.health === "stale_transport" &&
			session.hostProcessAlive === false,
	);
}

/**
 * A missed handshake does not prove a reboot. Require the adapter's OS-backed
 * Host absence observation before admitting automatic replacement; the existing
 * backend transaction still owns exact-generation retirement and creation.
 */
export function findRebootStaleManagedSource(
	sessions: readonly HmuxSessionSummary[],
	identity: ManagedSessionIdentity,
): HmuxSessionSummary | undefined {
	return findRebootStaleSource(sessions, identity, "managed");
}

function findRebootStaleStandaloneSource(
	sessions: readonly HmuxSessionSummary[],
	identity: ManagedSessionIdentity,
): HmuxSessionSummary | undefined {
	return findRebootStaleSource(sessions, identity, "standalone");
}

export interface AutomaticManagedRebootRecoveryCandidate {
	identity: string;
	agentId: string;
	conversationId: string;
	/** Where the Agent shows, on-screen Spaces first. None is needed: an Agent
	 * without a pane goes on in Work. */
	panes: readonly PaneLocation[];
	requireSocketOwnerAbsent?: true;
}

interface AutomaticManagedRebootRecoverySnapshot {
	agents: readonly Agent[];
	projects: readonly Project[];
	layouts: Readonly<Record<string, unknown>>;
	mounted?: Parameters<typeof agentPaneLocations>[1];
	sessions: readonly HmuxSessionSummary[];
	visibleDesktopIds: ReadonlySet<string>;
	/** Sessions lost before the app kept track (`earlierHostLosses`). */
	earlierLosses?: ReadonlySet<string>;
}

/** The exact Host is absent, or socket-free; the latter needs a broker recheck. */
function findHostGoneManagedSource(
	sessions: readonly HmuxSessionSummary[],
	identity: ManagedSessionIdentity,
): HmuxSessionSummary | undefined {
	return (
		findRebootStaleManagedSource(sessions, identity) ??
		sessions.find(
			(session) =>
				session.sessionId === identity.sessionId &&
				session.workspaceId === identity.workspaceId &&
				session.sessionClass === "managed" &&
				session.manifestLifecycle === "ready" &&
				session.lifecycle === "unavailable" &&
				session.health === "stale_transport" &&
				session.hostSocketOwnerAbsent === true,
		)
	);
}

/** Every local native Agent whose Host is gone though its program had not
 * ended, those on screen first. An exact conversation, an exact-resume
 * provider and a matching durable stop fence are mandatory. Panes only say
 * where to show the recovery: none, one or several start the same Agent. Only
 * one lost before the app kept track has to be on screen. */
export function automaticManagedRebootRecoveryCandidates(
	snapshot: AutomaticManagedRebootRecoverySnapshot,
): AutomaticManagedRebootRecoveryCandidate[] {
	const { visibleDesktopIds } = snapshot;
	const offScreen = (pane: PaneLocation | undefined) =>
		pane && visibleDesktopIds.has(pane.desktopId) ? 0 : 1;
	const locations = agentPaneLocations(snapshot.layouts, snapshot.mounted).sort(
		(left, right) => offScreen(left) - offScreen(right),
	);
	return snapshot.agents
		.flatMap((agent): AutomaticManagedRebootRecoveryCandidate[] => {
			const binding = agent.runtimeBinding;
			const project = snapshot.projects.find(
				(candidate) => candidate.id === agent.projectId,
			);
			if (
				agent.interactionProfile !== undefined ||
				// A switch this app saved for the agent's backend applies
				// nothing here any more (#3902): the agent comes back, and
				// its backend is then asked to keep the change.
				(agent.pendingCredentialSwitch !== undefined &&
					!savedForBackend(agent.pendingCredentialSwitch)) ||
				project?.kind !== "local" ||
				binding?.runtime !== "hmux_managed_v1" ||
				binding.source !== "local" ||
				binding.hostId !== "local" ||
				binding.sessionId !== agent.sessionId ||
				!providerSupportsExplicitResume(agent.provider)
			) {
				return [];
			}
			const source = findHostGoneManagedSource(snapshot.sessions, binding);
			const conversationId = managedConversationId(agent);
			if (
				!conversationId ||
				!binding.stopFence ||
				!source?.stopFence ||
				!sameHmuxManagedGeneration(source.stopFence, binding.stopFence)
			) {
				return [];
			}
			const panes = locations
				.filter((pane) => pane.agentId === agent.id)
				.map(({ desktopId, panelId }) => ({ desktopId, panelId }));
			if (
				snapshot.earlierLosses?.has(binding.sessionId) &&
				offScreen(panes[0])
			) {
				return [];
			}
			return [
				{
					identity: JSON.stringify([
						binding.workspaceId,
						binding.sessionId,
						source.terminalEpoch,
					]),
					agentId: agent.id,
					conversationId,
					panes,
					...(source.hostProcessAlive !== false
						? { requireSocketOwnerAbsent: true as const }
						: {}),
				},
			];
		})
		.sort(
			(left, right) =>
				offScreen(left.panes[0]) - offScreen(right.panes[0]) ||
				left.identity.localeCompare(right.identity),
		);
}

export interface AutomaticStandaloneRebootRecoveryCandidate {
	identity: string;
	desktopId: string;
	panelId: string;
	source: HmuxStandalonePaneBindingV1;
	sourceTerminalEpoch: string;
}

export interface AutomaticManagedShellRebootRecoveryCandidate {
	identity: string;
	desktopId: string;
	panelId: string;
}

/** Select exact visible managed local-shell panes that are no agent's. The
 * managed-shell replacement path repeats the pane and Host fences. */
export function automaticManagedShellRebootRecoveryCandidates(
	snapshot: Pick<
		AutomaticManagedRebootRecoverySnapshot,
		"agents" | "layouts" | "sessions" | "visibleDesktopIds"
	> &
		NamedProviders,
): AutomaticManagedShellRebootRecoveryCandidate[] {
	const candidates = new Map<
		string,
		AutomaticManagedShellRebootRecoveryCandidate
	>();
	for (const desktopId of snapshot.visibleDesktopIds) {
		const layout = snapshot.layouts[desktopId];
		if (!layout) continue;
		for (const panel of panelsFromLayout(layout)) {
			const binding = isTerminalPaneBindingV1(panel.params.binding)
				? panel.params.binding
				: undefined;
			if (
				binding?.runtime !== "hmux_managed_v1" ||
				!isHmuxLocalShellBinding(binding, panel.component) ||
				binding.sessionId !== panel.params.sessionId ||
				sessionHasAgent(binding.sessionId, snapshot)
			) {
				continue;
			}
			const source = findRebootStaleManagedSource(snapshot.sessions, binding);
			if (
				!source?.stopFence ||
				(binding.stopFence !== undefined &&
					!sameHmuxManagedGeneration(source.stopFence, binding.stopFence))
			) {
				continue;
			}
			const identity = JSON.stringify([
				binding.workspaceId,
				binding.sessionId,
				source.terminalEpoch,
			]);
			const candidate = { identity, desktopId, panelId: panel.id };
			const current = candidates.get(identity);
			if (
				!current ||
				`${desktopId}\0${panel.id}` < `${current.desktopId}\0${current.panelId}`
			) {
				candidates.set(identity, candidate);
			}
		}
	}
	return [...candidates.values()].sort((left, right) =>
		left.identity.localeCompare(right.identity),
	);
}

/** Select one visible pane per exact Dure-owned standalone generation that is
 * no agent's: an agent's shell stays as it is, as a managed one does. Every
 * other pane on the same shell restores to the same replacement. */
export function automaticStandaloneRebootRecoveryCandidates(
	snapshot: Pick<
		AutomaticManagedRebootRecoverySnapshot,
		"agents" | "layouts" | "sessions" | "visibleDesktopIds"
	> &
		NamedProviders,
): AutomaticStandaloneRebootRecoveryCandidate[] {
	const candidates = new Map<
		string,
		AutomaticStandaloneRebootRecoveryCandidate
	>();
	for (const desktopId of snapshot.visibleDesktopIds) {
		const layout = snapshot.layouts[desktopId];
		if (!layout) continue;
		for (const panel of panelsFromLayout(layout)) {
			const binding = isTerminalPaneBindingV1(panel.params.binding)
				? panel.params.binding
				: undefined;
			if (
				panel.component !== "terminal" ||
				binding?.runtime !== "hmux_standalone_v1" ||
				binding.source !== "local" ||
				binding.hostId !== "local" ||
				panel.params.managedShellMigration !== undefined ||
				sessionHasAgent(binding.sessionId, snapshot)
			) {
				continue;
			}
			const source = findRebootStaleStandaloneSource(
				snapshot.sessions,
				binding,
			);
			if (
				!source?.terminalEpoch ||
				source.retirementPolicy?.kind !==
					"after_graceful_last_client_departure_v1" ||
				source.retirementPolicy.gracePeriodMs !== 2_000
			) {
				continue;
			}
			const identity = JSON.stringify([
				binding.workspaceId,
				binding.sessionId,
				source.terminalEpoch,
			]);
			const candidate = {
				identity,
				desktopId,
				panelId: panel.id,
				source: binding,
				sourceTerminalEpoch: source.terminalEpoch,
			};
			const current = candidates.get(identity);
			if (
				!current ||
				`${desktopId}\0${panel.id}` < `${current.desktopId}\0${current.panelId}`
			) {
				candidates.set(identity, candidate);
			}
		}
	}
	return [...candidates.values()].sort((left, right) =>
		left.identity.localeCompare(right.identity),
	);
}
