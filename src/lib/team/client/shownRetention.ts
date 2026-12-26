import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type { ConversationId } from "@/lib/team/teamModel";

/** Keep recently viewed conversations and threads warm in memory without
 * letting long-lived sessions retain every visited channel forever. */
export const MAX_SHOWN_CONVERSATIONS = 24;
export const MAX_SHOWN_THREADS = 24;

/** Marks `key` as most-recently shown in `shown` and returns any oldest keys
 * evicted to stay within `limit`. Relies on JS Set insertion order. */
export function touchShown<K>(
	shown: Set<K>,
	key: K,
	limit: number,
): K[] {
	if (shown.has(key)) shown.delete(key);
	shown.add(key);
	const evicted: K[] = [];
	if (shown.size <= limit) return evicted;
	for (const candidate of shown) {
		if (shown.size - evicted.length <= limit) break;
		evicted.push(candidate);
	}
	for (const keyToDrop of evicted) shown.delete(keyToDrop);
	return evicted;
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
