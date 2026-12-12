import {
	listProviderConversations,
	type ProviderConversationRecord,
} from "@/lib/agents/providerConversationDiscovery";
import {
	newestProviderConversations,
	providerConversationSourceKey,
} from "@/lib/agents/providerConversationRecords";
import { createBroadcast } from "@/lib/state/broadcast";
import { sshHostSecretId } from "@/lib/ssh/sshCredentialClaim";
import type { SshHostConfig } from "@/types";

const RECENT_SESSION_HISTORY_STALE_MS = 30_000;

interface RecentSessionHistorySnapshot {
	entries: readonly ProviderConversationRecord[];
	loadState: "idle" | "loading" | "ready" | "error";
}

export interface RecentSessionHistoryResource {
	subscribe(listener: () => void): () => void;
	getSnapshot(scopeKey: string): RecentSessionHistorySnapshot;
	ensureLoaded(hosts: readonly SshHostConfig[]): Promise<void>;
	/** Lists every source again, or only the one named. Never waits for an
	 * earlier request. */
	refresh(hosts: readonly SshHostConfig[], sourceKey?: string): Promise<void>;
}

interface ScopeState {
	snapshot: RecentSessionHistorySnapshot;
	/** When every source was last asked for, which freshness counts from. */
	lastAttemptAt: number | null;
	lastRequestId: number;
	/** Requests no later one covers, by id, with the one source each lists;
	 * `undefined` stands for every source. */
	pending: Map<number, string | undefined>;
	/** The newest request that listed a source, or every source. An earlier
	 * one that ends later does not replace what it said. */
	listedBy: Map<string | undefined, number>;
	inFlight: Promise<void> | null;
}

const EMPTY_SNAPSHOT: RecentSessionHistorySnapshot = {
	entries: [],
	loadState: "idle",
};

/** A scope contains only connection identity, never plaintext credentials. */
export function recentSessionHistoryScopeKey(
	hosts: readonly SshHostConfig[],
): string {
	return JSON.stringify(
		hosts.map((host) => [
			host.id,
			host.host,
			host.port,
			host.user,
			host.auth,
			sshHostSecretId(host) ?? "",
			host.keyPath ?? "",
			Boolean(host.password),
		]),
	);
}

/**
 * Shared stale-while-revalidate projection of provider-owned session files.
 * Provider files remain authoritative; this resource only avoids rescanning
 * them when sidebar surfaces remount within the freshness window.
 */
export function createRecentSessionHistoryResource(
	load: (
		hosts: readonly SshHostConfig[],
		sourceKey?: string,
	) => Promise<readonly ProviderConversationRecord[]>,
	options: {
		now?: () => number;
		staleAfterMs?: number;
	} = {},
): RecentSessionHistoryResource {
	const now = options.now ?? Date.now;
	const staleAfterMs =
		options.staleAfterMs ?? RECENT_SESSION_HISTORY_STALE_MS;
	const changed = createBroadcast<void>();
	const scopes = new Map<string, ScopeState>();

	const scopeState = (scopeKey: string): ScopeState => {
		const existing = scopes.get(scopeKey);
		if (existing) return existing;
		const created: ScopeState = {
			snapshot: EMPTY_SNAPSHOT,
			lastAttemptAt: null,
			lastRequestId: 0,
			pending: new Map(),
			listedBy: new Map(),
			inFlight: null,
		};
		scopes.set(scopeKey, created);
		return created;
	};

	const publish = (scope: ScopeState, snapshot: RecentSessionHistorySnapshot) => {
		scope.snapshot = snapshot;
		changed.publish();
	};

	const refresh = (
		hosts: readonly SshHostConfig[],
		onlySource?: string,
	): Promise<void> => {
		const scope = scopeState(recentSessionHistoryScopeKey(hosts));
		// One source alone is no history to show: the first request lists all.
		const sourceKey = scope.lastAttemptAt === null ? undefined : onlySource;
		const requestId = ++scope.lastRequestId;
		for (const [id, covered] of scope.pending) {
			if (sourceKey === undefined || covered === sourceKey) {
				scope.pending.delete(id);
			}
		}
		scope.pending.set(requestId, sourceKey);
		if (sourceKey === undefined) scope.lastAttemptAt = now();
		publish(scope, {
			entries: scope.snapshot.entries,
			loadState: "loading",
		});
		const settle = (
			entries: readonly ProviderConversationRecord[],
			loadState: "ready" | "error",
		) => {
			scope.pending.delete(requestId);
			publish(scope, {
				entries,
				loadState: scope.pending.size > 0 ? "loading" : loadState,
			});
		};
		const operation = (async () => {
			try {
				const records = await load(hosts, sourceKey);
				if (!Array.isArray(records)) {
					throw new Error("invalid_provider_conversation_list_response");
				}
				const replaces = (record: ProviderConversationRecord) => {
					const key = providerConversationSourceKey(record);
					return (
						(sourceKey === undefined || key === sourceKey) &&
						requestId > (scope.listedBy.get(key) ?? 0) &&
						requestId > (scope.listedBy.get(undefined) ?? 0)
					);
				};
				const entries = newestProviderConversations([
					...scope.snapshot.entries.filter((record) => !replaces(record)),
					...records.filter(replaces),
				]);
				scope.listedBy.set(
					sourceKey,
					Math.max(requestId, scope.listedBy.get(sourceKey) ?? 0),
				);
				if (sourceKey === undefined) scope.lastAttemptAt = now();
				settle(entries, "ready");
			} catch {
				if (scope.pending.has(requestId)) {
					settle(scope.snapshot.entries, "error");
				}
			}
		})();
		if (sourceKey === undefined) {
			scope.inFlight = operation;
			void operation.then(() => {
				if (scope.inFlight === operation) scope.inFlight = null;
			});
		}
		return operation;
	};

	return {
		subscribe: (listener) => changed.subscribe(listener),
		getSnapshot(scopeKey) {
			return scopes.get(scopeKey)?.snapshot ?? EMPTY_SNAPSHOT;
		},
		ensureLoaded(hosts) {
			const scope = scopeState(recentSessionHistoryScopeKey(hosts));
			if (scope.inFlight) return scope.inFlight;
			if (scope.lastAttemptAt !== null) {
				const age = now() - scope.lastAttemptAt;
				if (age >= 0 && age < staleAfterMs) return Promise.resolve();
			}
			return refresh(hosts);
		},
		refresh,
	};
}

function createSharedResource(options: { now?: () => number } = {}) {
	return createRecentSessionHistoryResource(listProviderConversations, options);
}

let sharedResource = createSharedResource();

export function subscribeRecentSessionHistory(listener: () => void) {
	return sharedResource.subscribe(listener);
}

export function recentSessionHistorySnapshot(scopeKey: string) {
	return sharedResource.getSnapshot(scopeKey);
}

export function ensureRecentSessionHistory(hosts: readonly SshHostConfig[]) {
	return sharedResource.ensureLoaded(hosts);
}

export function refreshRecentSessionHistory(
	hosts: readonly SshHostConfig[],
	sourceKey?: string,
) {
	return sharedResource.refresh(hosts, sourceKey);
}

/** Test-only: all resource consumers must be unmounted before resetting. A
 *  test that exercises the freshness window passes its own clock instead of
 *  patching the global Date. */
export function resetRecentSessionHistoryForTests(
	options: { now?: () => number } = {},
) {
	sharedResource = createSharedResource(options);
}
