import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { noticeProfiles } from "@/lib/agents/agentBackendProfile";
import {
	listQueuedAgentStarts,
	type QueuedStartListSnapshot,
} from "@/lib/ipc/dureAgentStartQueue";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	isLocalBackendAwaited,
	onLocalBackendUp,
} from "@/lib/platform/previousBackend";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useStore } from "@/store";
import {
	type BackendStartQueueState,
	useWorkStartQueueStore,
} from "./workStartQueueStore";

/** Backstop poll interval for queued agent starts and computer room. Mutations
 * and local backend restarts refresh immediately via `refreshWorkStartQueue`. */
export const START_QUEUE_REFRESH_MS = 10_000;

/** Transient failed reads a profile's last queue snapshot outlives before clearing. */
export const START_QUEUE_FAILED_READS_KEPT = 2;

type RefreshListener = (profileId?: string) => void;
const refreshListeners = new Set<RefreshListener>();
const extraWatchedProfiles = new Set<string>();

/** Refreshes the start queue snapshot on `profileId` (or every watched profile).
 * Passing a profile id also ensures that profile is watched while Work inspects it. */
export function refreshWorkStartQueue(profileId?: string): void {
	if (profileId) extraWatchedProfiles.add(profileId);
	for (const listener of refreshListeners) listener(profileId);
}

/** Ensures a backend profile (such as a server chosen in Work New) is queried
 * for `agent_spawn.queue.v1` support and waiting starts. */
export function watchWorkStartQueueProfile(profileId: string): void {
	if (extraWatchedProfiles.has(profileId)) return;
	extraWatchedProfiles.add(profileId);
	for (const listener of refreshListeners) listener(profileId);
}

export interface WorkStartQueueRuntimeDependencies {
	readProfiles: () => string[];
	subscribe: (listener: () => void) => () => void;
	readQueue: (
		profileId: string,
	) => Promise<QueuedStartListSnapshot | undefined>;
	awaited: (profileId: string) => boolean;
	publish: (profileId: string, snapshot: BackendStartQueueState) => void;
	remove: (profileId: string) => void;
	subscribeRefresh: (listener: RefreshListener) => () => void;
	setInterval: (
		listener: () => void,
		intervalMs: number,
	) => ReturnType<typeof setInterval>;
	clearInterval: (timer: ReturnType<typeof setInterval>) => void;
}

const defaultDependencies: WorkStartQueueRuntimeDependencies = {
	readProfiles: () => {
		const { agents } = useStore.getState();
		const profiles = noticeProfiles(
			{ agents },
			directConversations().getState().sources,
		);
		for (const extra of extraWatchedProfiles) profiles.add(extra);
		return [...profiles].sort();
	},
	subscribe: (listener) => {
		const stopStore = useStore.subscribe((state, previous) => {
			if (state.agents !== previous.agents) listener();
		});
		// When a working agent finishes or becomes idle, room may have opened for
		// waiting starts — nudge a fresh read so the band updates promptly.
		const stopAttention = useAgentAttention.subscribe((state, previous) => {
			if (state.displayStates === previous.displayStates) return;
			const freed = Object.keys(previous.displayStates).some(
				(id) =>
					previous.displayStates[id] === "working" &&
					state.displayStates[id] !== "working",
			);
			if (freed) listener();
		});
		return () => {
			stopStore();
			stopAttention();
		};
	},
	readQueue: (profileId) => listQueuedAgentStarts(profileId),
	awaited: isLocalBackendAwaited,
	publish: (profileId, snapshot) =>
		useWorkStartQueueStore.getState().setProfileSnapshot(profileId, snapshot),
	remove: (profileId) =>
		useWorkStartQueueStore.getState().removeProfile(profileId),
	subscribeRefresh: (listener) => {
		refreshListeners.add(listener);
		const stopUp = onLocalBackendUp(() => listener(LOCAL_BACKEND_PROFILE));
		return () => {
			refreshListeners.delete(listener);
			stopUp();
		};
	},
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

interface ProfileReport {
	snapshot?: BackendStartQueueState;
	failures: number;
}

export function installWorkStartQueueRuntime(
	deps: WorkStartQueueRuntimeDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	const reports = new Map<string, ProfileReport>();
	const inflight = new Set<string>();
	const again = new Set<string>();

	const read = (profileId: string, asked = false) => {
		if (disposed || inflight.has(profileId)) return;
		inflight.add(profileId);
		void Promise.resolve()
			.then(() => deps.readQueue(profileId))
			.then(
				(result) => {
					if (disposed) return;
					const snapshot: BackendStartQueueState = result
						? {
								supported: true,
								items: result.items,
								room: result.room,
								routeAuthority: result.routeAuthority,
							}
						: {
								supported: false,
								items: [],
								room: null,
							};
					reports.set(profileId, { snapshot, failures: 0 });
					deps.publish(profileId, snapshot);
				},
				() => {
					if (disposed) return;
					const previous = reports.get(profileId);
					if (asked && previous?.snapshot) return;
					const failed = (previous?.failures ?? 0) + 1;
					const failures = deps.awaited(profileId)
						? Math.min(failed, START_QUEUE_FAILED_READS_KEPT)
						: failed;
					if (previous?.snapshot && failures <= START_QUEUE_FAILED_READS_KEPT) {
						reports.set(profileId, { ...previous, failures });
						return;
					}
					const cleared: BackendStartQueueState = {
						supported: false,
						items: [],
						room: null,
					};
					reports.set(profileId, { snapshot: cleared, failures });
					deps.publish(profileId, cleared);
				},
			)
			.finally(() => {
				inflight.delete(profileId);
				if (!disposed && again.delete(profileId)) read(profileId, true);
			});
	};

	const refreshAll = () => {
		if (disposed) return;
		const profiles = deps.readProfiles();
		for (const profileId of reports.keys()) {
			if (!profiles.includes(profileId)) {
				reports.delete(profileId);
				deps.remove(profileId);
			}
		}
		for (const profileId of profiles) read(profileId);
	};

	const request: RefreshListener = (profileId) => {
		if (disposed) return;
		if (profileId === undefined) return refreshAll();
		if (inflight.has(profileId)) again.add(profileId);
		else read(profileId, true);
	};

	const stopSubscribe = deps.subscribe(refreshAll);
	const stopRefresh = deps.subscribeRefresh(request);
	const timer = deps.setInterval(refreshAll, START_QUEUE_REFRESH_MS);
	refreshAll();

	return () => {
		if (disposed) return;
		disposed = true;
		stopSubscribe();
		stopRefresh();
		deps.clearInterval(timer);
	};
}
