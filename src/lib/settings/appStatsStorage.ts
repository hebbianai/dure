// Dedicated durable storage for cumulative activity counters (`AppStats`).
// Keeping stats outside the main `agent-ide` store ensures periodic work-time
// updates (~80 bytes) never serialize or rewrite the full workspace state.
// Increments commit transactionally as coalesced deltas on top of the durable
// counter values so concurrent windows never lose or regress increments.
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import {
	createReferenceAwareLocalStorage,
	isReadOnlyTauriWindow,
} from "@/lib/persistence/persistStorage";
import type { AppStats } from "@/lib/settings/notifyPrefs";
import { publishDurableStoreChanged } from "@/lib/workspace/window/durableStoreBroadcast";

export const APP_STATS_STORE_NAME = "agent-ide-stats";
const APP_STATS_STORE_VERSION = 1;

export type PersistedAppStatsState = {
	stats: AppStats;
};

type AppStatsDelta = Partial<
	Pick<AppStats, "agentsStarted" | "prsCreated" | "activeMs">
>;

function defaultStorage(): Pick<Storage, "getItem"> | undefined {
	try {
		return typeof localStorage === "undefined" ? undefined : localStorage;
	} catch {
		return undefined;
	}
}

function finiteNonNegative(value: unknown, fallback: number): number {
	return typeof value === "number" && Number.isFinite(value) && value >= 0
		? value
		: fallback;
}

function normalizeAppStats(
	value: unknown,
	fallbackSince = Date.now(),
): AppStats {
	const raw =
		value !== null && typeof value === "object" && !Array.isArray(value)
			? (value as Record<string, unknown>)
			: {};
	return {
		agentsStarted: finiteNonNegative(raw.agentsStarted, 0),
		prsCreated: finiteNonNegative(raw.prsCreated, 0),
		activeMs: finiteNonNegative(raw.activeMs, 0),
		since: finiteNonNegative(raw.since, fallbackSince),
	};
}

export function sameAppStats(left: AppStats, right: AppStats): boolean {
	return (
		left.agentsStarted === right.agentsStarted &&
		left.prsCreated === right.prsCreated &&
		left.activeMs === right.activeMs &&
		left.since === right.since
	);
}

export const durableAppStatsStorage =
	createReferenceAwareLocalStorage<PersistedAppStatsState>({
		onCommitted: (name) => void publishDurableStoreChanged(name),
	});

function readLegacyStats(
	storage: Pick<Storage, "getItem"> | undefined = defaultStorage(),
): AppStats | undefined {
	if (!storage) return undefined;
	try {
		const raw = storage.getItem(DURABLE_APP_STORE_NAME);
		if (!raw) return undefined;
		const parsed = JSON.parse(raw) as { state?: { stats?: unknown } };
		const candidate = parsed?.state?.stats;
		if (
			candidate === null ||
			candidate === undefined ||
			typeof candidate !== "object" ||
			Array.isArray(candidate)
		) {
			return undefined;
		}
		return normalizeAppStats(candidate);
	} catch {
		return undefined;
	}
}

let pendingDelta = { agentsStarted: 0, prsCreated: 0, activeMs: 0 };
let deltaFlushPromise: Promise<void> | undefined;
let lastApply: ((stats: AppStats) => void) | undefined;

function hasPendingDelta(): boolean {
	return (
		pendingDelta.agentsStarted > 0 ||
		pendingDelta.prsCreated > 0 ||
		pendingDelta.activeMs > 0
	);
}

function withPendingDelta(base: AppStats): AppStats {
	return {
		agentsStarted: base.agentsStarted + pendingDelta.agentsStarted,
		prsCreated: base.prsCreated + pendingDelta.prsCreated,
		activeMs: base.activeMs + pendingDelta.activeMs,
		since: base.since,
	};
}

function startDeltaFlush(): void {
	if (deltaFlushPromise || !hasPendingDelta()) return;
	const flush = async (): Promise<void> => {
		try {
			while (hasPendingDelta()) {
				let taken = { agentsStarted: 0, prsCreated: 0, activeMs: 0 };
				try {
					const committed = await durableAppStatsStorage.transact(
						APP_STATS_STORE_NAME,
						(current) => {
							taken = pendingDelta;
							pendingDelta = { agentsStarted: 0, prsCreated: 0, activeMs: 0 };
							const base = current?.state?.stats
								? normalizeAppStats(current.state.stats)
								: (readLegacyStats() ?? normalizeAppStats(undefined));
							const next: AppStats = {
								agentsStarted: base.agentsStarted + taken.agentsStarted,
								prsCreated: base.prsCreated + taken.prsCreated,
								activeMs: base.activeMs + taken.activeMs,
								since: base.since,
							};
							return {
								value: {
									version: APP_STATS_STORE_VERSION,
									state: { stats: next },
								},
								result: next,
							};
						},
					);
					lastApply?.(withPendingDelta(committed));
				} catch {
					// Restore uncommitted increments so a later flush retries them.
					pendingDelta.agentsStarted += taken.agentsStarted;
					pendingDelta.prsCreated += taken.prsCreated;
					pendingDelta.activeMs += taken.activeMs;
					break;
				}
			}
		} finally {
			deltaFlushPromise = undefined;
		}
	};
	deltaFlushPromise = flush();
}

/** Commits additive stats increments transactionally against durable storage.
 * Coalesces bursts arriving while the writer lock is held into one write and
 * reconciles the authoritative total back into the caller's store. */
export function enqueueAppStatsDelta(
	delta: AppStatsDelta,
	apply?: (stats: AppStats) => void,
): void {
	const agentsStarted = finiteNonNegative(delta.agentsStarted, 0);
	const prsCreated = finiteNonNegative(delta.prsCreated, 0);
	const activeMs = finiteNonNegative(delta.activeMs, 0);
	if (agentsStarted === 0 && prsCreated === 0 && activeMs === 0) return;
	if (isReadOnlyTauriWindow()) return;

	if (apply) lastApply = apply;
	pendingDelta.agentsStarted += agentsStarted;
	pendingDelta.prsCreated += prsCreated;
	pendingDelta.activeMs += activeMs;
	startDeltaFlush();
}

/** Waits for any queued stats delta transactions and storage turns to settle,
 * retrying any pending increments restored after an earlier transient failure. */
export async function flushAppStatsStorage(): Promise<void> {
	if (!deltaFlushPromise && hasPendingDelta()) {
		startDeltaFlush();
	}
	while (deltaFlushPromise) {
		await deltaFlushPromise;
	}
	await durableAppStatsStorage.flush();
}

/** Eagerly copies legacy `agent-ide.state.stats` into `agent-ide-stats` under
 * an atomic transaction before any `agent-ide` write strips the legacy field.
 * Concurrent upgrading windows adopt the committed stats if another window won. */
export async function migrateLegacyAppStatsIfNeeded(
	storage: Pick<Storage, "getItem"> | undefined = defaultStorage(),
	apply?: (stats: AppStats) => void,
): Promise<boolean> {
	if (isReadOnlyTauriWindow()) return false;
	if (storage?.getItem(APP_STATS_STORE_NAME) !== null) return false;
	const legacy = readLegacyStats(storage);
	if (!legacy) return false;
	const outcome = await durableAppStatsStorage.transact(
		APP_STATS_STORE_NAME,
		(current) => {
			if (current?.state?.stats) {
				return {
					value: current,
					result: { migrated: false, stats: normalizeAppStats(current.state.stats) },
				};
			}
			return {
				value: {
					version: APP_STATS_STORE_VERSION,
					state: { stats: legacy },
				},
				result: { migrated: true, stats: legacy },
			};
		},
	);
	apply?.(withPendingDelta(outcome.stats));
	return outcome.migrated;
}

/** Loads persisted stats from `agent-ide-stats`, falling back once to legacy
 * `agent-ide.state.stats` so upgrades preserve cumulative counters. */
export function readInitialAppStats(
	storage: Pick<Storage, "getItem"> | undefined = defaultStorage(),
	apply?: (stats: AppStats) => void,
): AppStats {
	const browserStorage = defaultStorage();
	try {
		const raw = storage?.getItem(APP_STATS_STORE_NAME);
		if (raw) {
			const parsed = JSON.parse(raw) as { state?: { stats?: unknown } };
			if (parsed?.state?.stats) return normalizeAppStats(parsed.state.stats);
		}
	} catch {
		// Fall through to legacy migration or fresh defaults.
	}
	const legacy = readLegacyStats(storage);
	if (legacy) {
		if (browserStorage && storage === browserStorage) {
			void migrateLegacyAppStatsIfNeeded(browserStorage, apply).catch(() => {});
		}
		return legacy;
	}
	return normalizeAppStats(undefined);
}

/** Reads the authoritative stats committed by another window and applies them
 * alongside any locally queued uncommitted delta. */
export async function rehydrateAppStatsFromDurableStorage(
	apply: (stats: AppStats) => void,
): Promise<void> {
	const stored = await durableAppStatsStorage.read(
		APP_STATS_STORE_NAME,
		(current) =>
			current?.state?.stats
				? normalizeAppStats(current.state.stats)
				: undefined,
	);
	if (stored) apply(withPendingDelta(stored));
}
