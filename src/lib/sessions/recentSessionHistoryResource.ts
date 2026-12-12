import {
	listProviderConversations,
	type ProviderConversationRecord,
} from "@/lib/agents/providerConversationDiscovery";
import {
	newestProviderConversations,
	providerConversationSourceKey,
} from "@/lib/agents/providerConversationSources";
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
	/** Lists every source again, or only the one named and those that could not
	 * be read last time. Never waits for an earlier request. */
	refresh(hosts: readonly SshHostConfig[], sourceKey?: string): Promise<void>;
}

/** What the last request that listed a source found. */
interface SourceRead {
	requestId: number;
	/** Its conversations. A read that failed keeps the ones known before. */
	records: readonly ProviderConversationRecord[];
	failed: boolean;
}

interface ScopeState {
	snapshot: RecentSessionHistorySnapshot;
	sources: Map<string, SourceRead>;
	/** The newest request for every source that ended. */
	readEverything: number;
	/** When every source was last asked for, which freshness counts from. */
	lastAttemptAt: number | null;
	lastRequestId: number;
	/** Requests no later one covers, by id, with the one source each lists;
	 * `undefined` stands for every source. */
	pending: Map<number, string | undefined>;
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
		sourceKey: string | undefined,
		onUnread: (sourceKey: string) => void,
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
			sources: new Map(),
			readEverything: 0,
			inFlight: null,
		};
		scopes.set(scopeKey, created);
		return created;
	};

	const publish = (scope: ScopeState, snapshot: RecentSessionHistorySnapshot) => {
		scope.snapshot = snapshot;
		changed.publish();
	};

	/** Takes over what a request found, except where a later one already did.
	 * Returns whether it said anything new. */
	const take = (
		scope: ScopeState,
		requestId: number,
		sourceKey: string | undefined,
		records: readonly ProviderConversationRecord[],
		unread: ReadonlySet<string>,
	): boolean => {
		const found = new Map<string, ProviderConversationRecord[]>();
		for (const record of records) {
			const key = providerConversationSourceKey(record);
			const known = found.get(key);
			if (known) known.push(record);
			else found.set(key, [record]);
		}
		const asked =
			sourceKey === undefined
				? new Set([...scope.sources.keys(), ...found.keys(), ...unread])
				: [sourceKey];
		let taken = false;
		for (const key of asked) {
			const before = scope.sources.get(key);
			if (Math.max(before?.requestId ?? 0, scope.readEverything) > requestId) {
				continue;
			}
			const failed = unread.has(key);
			scope.sources.set(key, {
				requestId,
				records: (failed ? before?.records : found.get(key)) ?? [],
				failed,
			});
			taken = true;
		}
		if (sourceKey === undefined) {
			scope.readEverything = Math.max(scope.readEverything, requestId);
		}
		return taken;
	};

	const read = (
		scope: ScopeState,
		hosts: readonly SshHostConfig[],
		sourceKey: string | undefined,
	): Promise<void> => {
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
		const settle = (loadState: "ready" | "error", taken: boolean) => {
			// A later request covers this one, and may already have ended.
			const awaited = scope.pending.delete(requestId);
			if (!awaited && !taken) return;
			if (awaited && sourceKey === undefined) scope.lastAttemptAt = now();
			publish(scope, {
				entries: taken
					? newestProviderConversations(
							[...scope.sources.values()].flatMap((source) => source.records),
						)
					: scope.snapshot.entries,
				loadState: scope.pending.size > 0 ? "loading" : loadState,
			});
		};
		const operation = (async () => {
			const unread = new Set<string>();
			try {
				const records = await load(hosts, sourceKey, (key) => unread.add(key));
				if (!Array.isArray(records)) {
					throw new Error("invalid_provider_conversation_list_response");
				}
				settle("ready", take(scope, requestId, sourceKey, records, unread));
			} catch {
				settle("error", false);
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

	const refresh = (
		hosts: readonly SshHostConfig[],
		sourceKey?: string,
	): Promise<void> => {
		const scope = scopeState(recentSessionHistoryScopeKey(hosts));
		// One source alone is no history to show: the first request lists all.
		if (sourceKey === undefined || scope.lastAttemptAt === null) {
			return read(scope, hosts, undefined);
		}
		// A host that slept is asked again whenever something happens, as long
		// as nobody is waiting for it already.
		const awaited = new Set(scope.pending.values());
		for (const [key, source] of scope.sources) {
			if (
				source.failed &&
				key !== sourceKey &&
				!awaited.has(key) &&
				!awaited.has(undefined)
			) {
				void read(scope, hosts, key);
			}
		}
		return read(scope, hosts, sourceKey);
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
