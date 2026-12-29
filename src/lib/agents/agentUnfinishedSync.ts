// Mirrors each backend's unfinished-agent notices (`agent_unfinished.v1`)
// into `useAgentUnfinished` for every listed and direct-conversation agent
// across local and SSH profiles (#4859).
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import { useAgentUnfinished } from "@/lib/agents/agentUnfinishedStore";
import { installBackendProfileFeedWatch } from "@/lib/agents/backendProfileFeedWatch";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import {
	AGENT_UNFINISHED_BATCH,
	agentUnfinishedRefused,
	agentUnfinishedUnsupported,
	readAgentUnfinished,
	subscribeDureAgentUnfinishedChanges,
} from "@/lib/ipc/dureAgentUnfinished";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import { useStore } from "@/store";
import { readWorkClaimProgress, workClaimProgressUnsupported } from "@/lib/ipc/dureWorkClaims";
import { useWindowSidebarStore, windowMainView } from "@/lib/sidebar/windowSidebarStore";

/** How long a backend rests after a transport failure before retrying. */
export const UNFINISHED_RETRY_MS = 60_000;
const PROGRESS_REFRESH_MS = 5 * 60_000;

export interface AgentUnfinishedBackends {
	read: typeof readAgentUnfinished;
	progress?: typeof readWorkClaimProgress;
	/** Follows each backend's unfinished-change feed; returns the stop. */
	watch(
		listener: AgentChangeListener,
		opened: (profile: string) => void,
		withdrawn: (profile: string) => void,
	): () => void;
	/** Optional direct-conversation rows source (for unlisted remote/headless agents). */
	directRows?(): readonly DirectConversation[];
	subscribeDirect?(listener: () => void): () => void;
}

function collectProfileTargets(
	directRows: readonly DirectConversation[],
): ReadonlyMap<string, ReadonlySet<string>> {
	const byProfile = new Map<string, Set<string>>();
	const add = (profileId: string | undefined, agentId: string | undefined) => {
		if (!profileId || !agentId) return;
		let ids = byProfile.get(profileId);
		if (!ids) {
			ids = new Set<string>();
			byProfile.set(profileId, ids);
		}
		ids.add(agentId);
	};
	for (const agent of useStore.getState().agents) {
		add(agentManagerBackendProfileId(agent), agent.id);
	}
	for (const row of directRows) {
		add(row.source.profile, liveDirectAgentId(row));
	}
	return byProfile;
}

const DEFAULT_BACKENDS: AgentUnfinishedBackends = {
	read: readAgentUnfinished,
	progress: readWorkClaimProgress,
	directRows: () => directConversations().getState().rows,
	subscribeDirect: (listener) => directConversations().subscribe(listener),
	watch: (listener, opened, withdraw) =>
		installBackendProfileFeedWatch({
			profiles: (state) => {
				const profiles = new Set<string>();
				for (const agent of state.agents) {
					const profileId = agentManagerBackendProfileId(agent);
					if (profileId) profiles.add(profileId);
				}
				for (const row of directConversations().getState().rows) {
					if (row.source.profile && liveDirectAgentId(row)) {
						profiles.add(row.source.profile);
					}
				}
				return profiles;
			},
			onProfilesChanged: (reconcile) =>
				directConversations().subscribe(reconcile),
			subscribe: subscribeDureAgentUnfinishedChanges,
			apply: (profileId, event) =>
				listener(
					profileId,
					event.kind === "changed" ? event.agentIds : undefined,
				),
			opened,
			withdraw,
		}),
};

/** Keeps `useAgentUnfinished` synchronized with every backend hosting agents
 * shown in this window. Runs quietly on older backends lacking `agent_unfinished.v1`. */
export function installAgentUnfinishedSync(
	backends: AgentUnfinishedBackends = DEFAULT_BACKENDS,
): () => void {
	let disposed = false;
	/** `${profileId}:${agentId}` already read since the last change event. */
	const answered = new Set<string>();
	/** `${profileId}:${agentId}` terminally refused by its backend. */
	const refused = new Set<string>();
	/** Backends lacking `agent_unfinished.v1` until their feed later opens. */
	const unsupported = new Set<string>();
	/** Backends resting after a transport failure. */
	const resting = new Set<string>();
	/** Profiles with a list request currently in flight. */
	const open = new Set<string>();
	/** Agent IDs invalidated while a list request for their profile was in flight. */
	const dirtyWhileOpen = new Map<string, Set<string> | "all">();
	// A missed change invalidates the whole profile, even when the feed
	// names only a worker. Reuse the unfinished retry tick for the fallback.
	const nextProgress = new Map<string, number>();
	const readingProgress = new Set<string>();
	const subscribed = new Set<string>();

	const readProgress = async (profile: string) => {
		if (!backends.progress || readingProgress.has(profile) ||
			(nextProgress.get(profile) ?? 0) > Date.now()) return;
		readingProgress.add(profile);
		nextProgress.set(profile, Date.now() + PROGRESS_REFRESH_MS);
		try {
			const { items, complete } = await backends.progress(profile);
			// A change or a withdrawn profile during the read invalidates
			// the answer. An incomplete empty read couldn't read the claims.
			if (!disposed && nextProgress.has(profile) && (complete || items.length)) {
				useAgentUnfinished.getState().applyProgress(profile, items);
			}
		} catch (error) {
			if (!disposed && nextProgress.has(profile) && workClaimProgressUnsupported(error)) {
				nextProgress.set(profile, Infinity);
				useAgentUnfinished.getState().applyProgress(profile, []);
			}
			// A transport failure says nothing about the last known claims.
		} finally {
			readingProgress.delete(profile);
			if (!nextProgress.has(profile)) step();
		}
	};

	const targets = () =>
		collectProfileTargets(backends.directRows ? backends.directRows() : []);

	const prune = (byProfile: ReadonlyMap<string, ReadonlySet<string>>) => {
		const valid = new Set<string>();
		for (const [profileId, ids] of byProfile) {
			for (const id of ids) valid.add(unfinishedKey(profileId, id));
		}
		for (const key of answered) {
			if (!valid.has(key)) answered.delete(key);
		}
		for (const key of refused) {
			if (!valid.has(key)) refused.delete(key);
		}
		useAgentUnfinished.getState().pruneKeys(valid);
	};

	const readBatch = async (profileId: string, batch: readonly string[]) => {
		if (open.has(profileId)) return;
		open.add(profileId);
		const keys = batch.map((id) => unfinishedKey(profileId, id));
		for (const key of keys) answered.add(key);
		try {
			const entries = await backends.read(profileId, batch);
			if (disposed) return;
			const dirty = dirtyWhileOpen.get(profileId);
			dirtyWhileOpen.delete(profileId);
			if (dirty === "all") {
				for (const key of keys) answered.delete(key);
			} else if (dirty) {
				const cleanIds: string[] = [];
				for (const id of batch) {
					if (dirty.has(id)) {
						answered.delete(unfinishedKey(profileId, id));
					} else {
						cleanIds.push(id);
					}
				}
				if (cleanIds.length > 0) {
					useAgentUnfinished.getState().applyBatch(profileId, cleanIds, entries);
				}
			} else {
				useAgentUnfinished.getState().applyBatch(profileId, batch, entries);
			}
		} catch (error) {
			dirtyWhileOpen.delete(profileId);
			for (const key of keys) answered.delete(key);
			if (agentUnfinishedUnsupported(error)) unsupported.add(profileId);
			else if (agentUnfinishedRefused(error)) {
				for (const key of keys) refused.add(key);
			} else resting.add(profileId);
		} finally {
			open.delete(profileId);
		}
		step();
	};

	const step = () => {
		if (disposed) return;
		const byProfile = targets();
		prune(byProfile);
		for (const profile of nextProgress.keys()) {
			if (!byProfile.has(profile)) nextProgress.delete(profile);
		}
		// A change while hidden already invalidated the next read, but
		// the old snapshot must still go when the profile leaves.
		const store = useAgentUnfinished.getState();
		for (const profile of store.progress.keys()) {
			if (!byProfile.has(profile)) store.applyProgress(profile, []);
		}
		const workVisible = windowMainView() === "work" &&
			(typeof document === "undefined" || document.visibilityState !== "hidden");
		for (const [profileId, ids] of byProfile) {
			if (workVisible) void readProgress(profileId);
			if (
				unsupported.has(profileId) ||
				resting.has(profileId) ||
				open.has(profileId)
			) {
				continue;
			}
			const unread: string[] = [];
			for (const id of ids) {
				const key = unfinishedKey(profileId, id);
				if (refused.has(key) || answered.has(key)) continue;
				unread.push(id);
				if (unread.length >= AGENT_UNFINISHED_BATCH) break;
			}
			if (unread.length > 0) void readBatch(profileId, unread);
		}
	};

	const unsubscribeStore = useStore.subscribe((state, previous) => {
		if (state.agents !== previous.agents) step();
	});
	const unsubscribeDirect = backends.subscribeDirect?.(() => step());
	const changed: AgentChangeListener = (profileId, agentIds) => {
		unsupported.delete(profileId);
		resting.delete(profileId);
		if (open.has(profileId)) {
			if (!agentIds) {
				dirtyWhileOpen.set(profileId, "all");
			} else {
				const current = dirtyWhileOpen.get(profileId);
				if (current !== "all") {
					const next = current ?? new Set<string>();
					for (const id of agentIds) next.add(id);
					dirtyWhileOpen.set(profileId, next);
				}
			}
		}
		const targetIds = agentIds ?? [...(targets().get(profileId) ?? [])];
		for (const id of targetIds) {
			const key = unfinishedKey(profileId, id);
			answered.delete(key);
			refused.delete(key);
		}
		step();
	};
	const stopWatching = backends.watch((profileId, agentIds) => {
		nextProgress.delete(profileId);
		changed(profileId, agentIds);
	}, (profileId) => {
		subscribed.add(profileId);
		changed(profileId);
	}, (profileId) => {
		if (subscribed.delete(profileId)) nextProgress.delete(profileId);
	});
	const stopSidebar = useWindowSidebarStore.subscribe((state, previous) => {
		if (state.tab !== previous.tab && state.tab === "work") {
			nextProgress.clear();
			step();
		}
	});
	if (typeof document !== "undefined") document.addEventListener("visibilitychange", step);
	const timer = setInterval(() => {
		resting.clear();
		step();
	}, UNFINISHED_RETRY_MS);
	step();
	return () => {
		disposed = true;
		unsubscribeStore();
		unsubscribeDirect?.();
		stopWatching();
		stopSidebar();
		if (typeof document !== "undefined") document.removeEventListener("visibilitychange", step);
		clearInterval(timer);
	};
}
