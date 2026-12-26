import { installAgentFactSync, type NamedChildren } from "@/lib/agents/agentManagerLinkSync";
import { installAgentWorkTimeStats } from "@/lib/agents/agentWorkTimeStats";
import { installAgentRuntimeChangeWatch, type RuntimeChanges } from "@/lib/agents/agentRuntimeChangeWatch";
import {
	type AgentRuntimeProjectionReconciler,
	installAgentRuntimeProjectionReconciliationRuntime,
} from "@/lib/agents/agentRuntimeProjectionReconciliationRuntime";
import { reconcileCanonicalAgentStopsOnceV1 } from "@/lib/agents/canonicalAgentStopRuntime";
import {
	installManagedAgentSemanticObserverRuntime,
	type ManagedAgentRuntimeProjectionRefresh,
} from "@/lib/agents/managedAgentSemanticObserverRuntime";
import { installProviderConversationMetadataRuntime } from "@/lib/agents/providerConversationMetadataRuntime";
import { installUnlistedManagerListing } from "@/lib/agents/unlistedManagerListing";
import { installWorkAgentListing } from "@/lib/work/workAgentListing";
import { hmux, volumeSpace } from "@/lib/ipc";
import {
	type DiscoveryStateGcReport,
	installDiscoveryStateGcService,
} from "@/lib/maintenance/discoveryStateGcService";
import { startRegistrySync } from "@/lib/persistence/registry";
import {
	snapshotAppStateOnStartup,
	snapshotAppStateOnQuit,
} from "@/lib/persistence/appStateSnapshot";
import { qaLog } from "@/lib/qa/qaLog";
import { installLowDiskWorktreeService } from "@/lib/scm/worktrees/lowDiskWorktreeService";
import { localRepositoryProjects } from "@/lib/scm/worktrees/worktreeReclaim";
import {
	getWorktreeReclaimState,
	scanProjectWorktrees,
	setLowDiskSpace,
} from "@/lib/scm/worktrees/worktreeReclaimStore";
import { installConversationContinuationRuntime } from "@/lib/sessions/recovery/conversationContinuationRuntime";
import { reconcilePersistedLocalProjects } from "@/lib/spaces/localProjectReconciliation";
import { installRemoteRepositoryKeys } from "@/lib/spaces/remoteRepositoryKeys";
import { startWindowServices } from "@/lib/workspace/windowServices";
import { useStore } from "@/store";

interface MainWindowGlobalServices {
	installWorkTimeStats(): () => void;
	installRuntimeProjectionReconciler(): AgentRuntimeProjectionReconciler;
	installManagedAgentSemanticObserver(
		refreshRuntimeProjection: ManagedAgentRuntimeProjectionRefresh,
	): () => void;
	installRuntimeChangeWatch(
		refreshRuntimeProjection: ManagedAgentRuntimeProjectionRefresh,
		changed: RuntimeChanges,
	): () => void;
	installProviderConversationMetadata(): () => void;
	installConversationContinuation(): () => void;
	installManagerLinkSync(children: NamedChildren, followRuntime: (tell: RuntimeChanges) => void): () => void;
	installUnlistedManagers(follow: (tell: NamedChildren) => void): () => void;
	installWorkAgents(): () => void;
	installDiscoveryStateGc(): () => void;
	installLowDiskWorktrees(): () => void;
	reconcileCanonicalStops(): Promise<unknown>;
	reconcileProjects(): Promise<void>;
	installRemoteRepositoryKeys(): () => void;
	startRegistry(): () => void;
}

const defaultServices: MainWindowGlobalServices = {
	installWorkTimeStats: installAgentWorkTimeStats,
	installRuntimeProjectionReconciler:
		installAgentRuntimeProjectionReconciliationRuntime,
	installManagedAgentSemanticObserver: (refreshRuntimeProjection) =>
		installManagedAgentSemanticObserverRuntime(
			undefined,
			refreshRuntimeProjection,
		),
	installRuntimeChangeWatch: (refreshRuntimeProjection, changed) =>
		installAgentRuntimeChangeWatch(refreshRuntimeProjection, undefined, changed),
	installProviderConversationMetadata: installProviderConversationMetadataRuntime,
	installConversationContinuation: () =>
		installConversationContinuationRuntime(),
	installManagerLinkSync: installAgentFactSync,
	installUnlistedManagers: (follow) => installUnlistedManagerListing(undefined, follow),
	installWorkAgents: () => installWorkAgentListing(),
	installDiscoveryStateGc: () =>
		installDiscoveryStateGcService({
			runGc: (mode) => hmux.localStateGc<DiscoveryStateGcReport>(mode),
			log: (event) => qaLog("stateGc", event),
		}),
	installLowDiskWorktrees: () =>
		installLowDiskWorktreeService({
			localProjectPaths: () =>
				localRepositoryProjects(useStore.getState().projects).map(
					(project) => project.path,
				),
			volumeSpace: (paths) => volumeSpace(paths),
			scanProject: scanProjectWorktrees,
			setLowDisk: setLowDiskSpace,
			state: getWorktreeReclaimState,
		}),
	reconcileCanonicalStops: reconcileCanonicalAgentStopsOnceV1,
	reconcileProjects: reconcilePersistedLocalProjects,
	installRemoteRepositoryKeys,
	startRegistry: startRegistrySync,
};

/** Owns installed subscriptions through startup failure or main-window cleanup.
 * The app's alerts are not among them: they follow the window that shows
 * them (alertingWindowServices.ts), main while it is open. */
export function startMainWindowGlobalServices(
	services: MainWindowGlobalServices = defaultServices,
): () => void {
	return startWindowServices("main-window services", (own) => {
		own(services.installWorkTimeStats());
		const runtimeProjectionReconciler =
			services.installRuntimeProjectionReconciler();
		own(() => runtimeProjectionReconciler.stop());
		own(
			services.installManagedAgentSemanticObserver(
				runtimeProjectionReconciler.request,
			),
		);
		let runtime: RuntimeChanges | undefined;
		own(services.installRuntimeChangeWatch(runtimeProjectionReconciler.request, (profile, ids) => runtime?.(profile, ids)));
		own(services.installProviderConversationMetadata());
		own(services.installConversationContinuation());
		let children: NamedChildren | undefined;
		own(services.installManagerLinkSync((named) => children?.(named), (tell) => { runtime = tell; }));
		own(services.installUnlistedManagers((tell) => { children = tell; }));
		own(services.installWorkAgents());
		own(services.installDiscoveryStateGc());
		own(services.installLowDiskWorktrees());
		void services.reconcileProjects();
		own(services.installRemoteRepositoryKeys());
		own(services.startRegistry());
		void services.reconcileCanonicalStops();

		// Take initial snapshot on startup
		snapshotAppStateOnStartup();

		// Take snapshot on quit (beforeunload) - only in browser environment
		if (typeof window !== "undefined") {
			const beforeUnloadHandler = () => void snapshotAppStateOnQuit();
			window.addEventListener("beforeunload", beforeUnloadHandler);
			own(() =>
				window.removeEventListener("beforeunload", beforeUnloadHandler),
			);
		}
	});
}
