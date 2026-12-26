import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

/** Keep recently viewed conversations and threads warm in memory without
 * letting long-lived sessions retain every visited channel forever. */
export const MAX_SHOWN_CONVERSATIONS = 24;
export const MAX_SHOWN_THREADS = 24;

/** Tracks keys currently displayed on screen (`active`, never evicted) alongside
 * a bounded LRU cache of recently closed keys (`released`). */
export interface ShownRetention<K> {
	readonly active: Map<K, number>;
	readonly released: Set<K>;
}

export function createShownRetention<K>(): ShownRetention<K> {
	return { active: new Map(), released: new Set() };
}

/** Retains `key` as actively shown on screen so it cannot be evicted while
 * mounted, incrementing its ref-count when displayed in more than one view. */
export function retainShown<K>(retention: ShownRetention<K>, key: K): void {
	retention.released.delete(key);
	retention.active.set(key, (retention.active.get(key) ?? 0) + 1);
}

/** Releases one active hold on `key`. Once no view holds it, moves `key` to the
 * most-recent end of the warm `released` LRU and returns any oldest released
 * keys evicted past `limit`. */
export function releaseShown<K>(
	retention: ShownRetention<K>,
	key: K,
	limit: number,
): K[] {
	const count = retention.active.get(key) ?? 0;
	if (count > 1) {
		retention.active.set(key, count - 1);
		return [];
	}
	retention.active.delete(key);
	if (retention.released.has(key)) retention.released.delete(key);
	retention.released.add(key);
	const evicted: K[] = [];
	if (retention.released.size <= limit) return evicted;
	for (const candidate of retention.released) {
		if (retention.released.size - evicted.length <= limit) break;
		evicted.push(candidate);
	}
	for (const keyToDrop of evicted) retention.released.delete(keyToDrop);
	return evicted;
}

/** Every key currently retained in memory (active views plus warm cache). */
export function retainedShownKeys<K>(retention: ShownRetention<K>): K[] {
	return [...retention.active.keys(), ...retention.released];
}

/** Per-organization active/warm view retention with bounded release eviction. */
export function createShownViews(
	update: (
		organization: OrganizationId,
		change: (ws: WorkspaceState) => WorkspaceState,
	) => void,
) {
	const byOrg = new Map<
		OrganizationId,
		{
			conversations: ShownRetention<ConversationId>;
			threads: ShownRetention<string>;
		}
	>();
	const entryFor = (organization: OrganizationId) => {
		let entry = byOrg.get(organization);
		if (!entry) {
			entry = {
				conversations: createShownRetention(),
				threads: createShownRetention(),
			};
			byOrg.set(organization, entry);
		}
		return entry;
	};
	return {
		delete(organization: OrganizationId): void {
			byOrg.delete(organization);
		},
		conversations(organization: OrganizationId): ConversationId[] {
			return retainedShownKeys(entryFor(organization).conversations);
		},
		threads(organization: OrganizationId): string[] {
			return retainedShownKeys(entryFor(organization).threads);
		},
		retainConversation(organization: OrganizationId, conversation: ConversationId): () => void {
			const view = entryFor(organization);
			retainShown(view.conversations, conversation);
			let released = false;
			return () => {
				if (released) return;
				released = true;
				const evicted = releaseShown(
					view.conversations,
					conversation,
					MAX_SHOWN_CONVERSATIONS,
				);
				if (evicted.length > 0) {
					update(organization, (ws) => withoutEvictedConversations(ws, evicted));
				}
			};
		},
		retainThread(organization: OrganizationId, key: string): () => void {
			const view = entryFor(organization);
			retainShown(view.threads, key);
			let released = false;
			return () => {
				if (released) return;
				released = true;
				const evicted = releaseShown(view.threads, key, MAX_SHOWN_THREADS);
				if (evicted.length > 0) {
					update(organization, (ws) => withoutEvictedThreads(ws, evicted));
				}
			};
		},
	};
}

/** Drops retained timeline/member pages for evicted conversations while keeping
 * listed metadata and grants intact so sidebar rows remain authoritative. */
export function withoutEvictedConversations(
	workspace: WorkspaceState,
	evicted: readonly ConversationId[],
): WorkspaceState {
	if (evicted.length === 0) return workspace;
	let timelines: Map<ConversationId, WorkspaceState["timelines"] extends ReadonlyMap<ConversationId, infer V> ? V : never> | undefined;
	let members: Map<ConversationId, readonly string[]> | undefined;
	let moreMembers: Map<ConversationId, string> | undefined;
	for (const conversation of evicted) {
		if (workspace.timelines.has(conversation)) {
			timelines ??= new Map(workspace.timelines);
			timelines.delete(conversation);
		}
		if (workspace.members.has(conversation)) {
			members ??= new Map(workspace.members);
			members.delete(conversation);
		}
		if (workspace.moreMembers.has(conversation)) {
			moreMembers ??= new Map(workspace.moreMembers);
			moreMembers.delete(conversation);
		}
	}
	if (!timelines && !members && !moreMembers) return workspace;
	return {
		...workspace,
		...(timelines ? { timelines } : {}),
		...(members ? { members } : {}),
		...(moreMembers ? { moreMembers } : {}),
	};
}

/** Drops retained message windows for evicted threads. */
export function withoutEvictedThreads(
	workspace: WorkspaceState,
	evicted: readonly string[],
): WorkspaceState {
	if (evicted.length === 0) return workspace;
	let threads: Map<string, WorkspaceState["threads"] extends ReadonlyMap<string, infer V> ? V : never> | undefined;
	for (const key of evicted) {
		if (workspace.threads.has(key)) {
			threads ??= new Map(workspace.threads);
			threads.delete(key);
		}
	}
	if (!threads) return workspace;
	return { ...workspace, threads };
}
