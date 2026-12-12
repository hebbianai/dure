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
	/** Lists every source again, and never waits for an earlier request. Or
	 * lists only the sources named, none twice at once: what is asked while one
	 * is read is read once more after that. The sources that could not be read
	 * last time are then asked again too. */
	refresh(
		hosts: readonly SshHostConfig[],
		sourceKeys?: ReadonlySet<string>,
	): Promise<void>;
}

/** What a source last said, and since when it has not answered. */
interface SourceRead {
	/** The request that found its conversations. */
	requestId: number;
	records: readonly ProviderConversationRecord[];
	/** The newest request that could not read it. */
	failedBy: number;
}

/** A source being read by itself. */
interface SourceRun {
	/** It was asked for again meanwhile. */
	again: boolean;
	done: Promise<void>;
}

interface ScopeState {
	snapshot: RecentSessionHistorySnapshot;
	sources: Map<string, SourceRead>;
	running: Map<string, SourceRun>;
	/** The newest request for every source that ended. A source it did not name
	 * had no conversations then. */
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
			running: new Map(),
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
			const failedBy = before?.failedBy ?? 0;
			if (unread.has(key)) {
				// It keeps what it said, and an earlier request may still answer.
				scope.sources.set(key, {
					requestId: before?.requestId ?? scope.readEverything,
					records: before?.records ?? [],
					failedBy: Math.max(failedBy, requestId),
				});
			} else if ((before?.requestId ?? scope.readEverything) < requestId) {
				const records = found.get(key) ?? [];
				scope.sources.set(key, { requestId, records, failedBy });
				taken = true;
			}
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

	const readSource = (
		scope: ScopeState,
		hosts: readonly SshHostConfig[],
		sourceKey: string,
	): Promise<void> => {
		const running = scope.running.get(sourceKey);
		if (running) {
			running.again = true;
			return running.done;
		}
		const run: SourceRun = { again: false, done: Promise.resolve() };
		scope.running.set(sourceKey, run);
		run.done = (async () => {
			do {
				run.again = false;
				await read(scope, hosts, sourceKey);
			} while (run.again);
			scope.running.delete(sourceKey);
		})();
		return run.done;
	};

	const refresh = async (
		hosts: readonly SshHostConfig[],
		sourceKeys?: ReadonlySet<string>,
	): Promise<void> => {
		const scope = scopeState(recentSessionHistoryScopeKey(hosts));
		// Some sources alone are no history to show: the first request lists all.
		if (sourceKeys === undefined || scope.lastAttemptAt === null) {
			return read(scope, hosts, undefined);
		}
		// A host that slept is asked again whenever something happens, once.
		const unanswered = [...scope.sources].filter(
			([key, source]) =>
				source.failedBy > source.requestId &&
				!sourceKeys.has(key) &&
				!scope.running.has(key),
		);
		const asked = [...sourceKeys].map((key) => readSource(scope, hosts, key));
		if (!scope.inFlight) {
			for (const [key] of unanswered) void readSource(scope, hosts, key);
		}
		await Promise.all(asked);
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
	sourceKeys?: ReadonlySet<string>,
) {
	return sharedResource.refresh(hosts, sourceKeys);
}

/** Test-only: all resource consumers must be unmounted before resetting. A
 *  test that exercises the freshness window passes its own clock instead of
 *  patching the global Date. */
export function resetRecentSessionHistoryForTests(
	options: { now?: () => number } = {},
) {
	sharedResource = createSharedResource(options);
}
