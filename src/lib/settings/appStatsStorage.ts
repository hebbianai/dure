// Dedicated durable storage for cumulative activity counters (`AppStats`).
// Keeping stats outside the main `agent-ide` store ensures periodic work-time
// updates (~80 bytes) never serialize or rewrite the full workspace state.
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import {
	createReferenceAwareLocalStorage,
	isReadOnlyTauriWindow,
	rehydrateFromDurableStorage,
} from "@/lib/persistence/persistStorage";
import type { AppStats } from "@/lib/settings/notifyPrefs";
import { publishDurableStoreChanged } from "@/lib/workspace/window/durableStoreBroadcast";

export const APP_STATS_STORE_NAME = "agent-ide-stats";
const APP_STATS_STORE_VERSION = 1;

export type PersistedAppStatsState = {
	stats: AppStats;
};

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

function mergeCounter(
	base: number | undefined,
	local: number,
	remote: number,
): number {
	if (base !== undefined && local >= base && remote >= base) {
		return base + (local - base) + (remote - base);
	}
	return Math.max(local, remote);
}

export function convergeAppStats(
	base: AppStats | undefined,
	local: AppStats,
	remote: AppStats,
): AppStats {
	const sinceCandidates = [local.since, remote.since].filter((v) => v > 0);
	return {
		agentsStarted: mergeCounter(
			base?.agentsStarted,
			local.agentsStarted,
			remote.agentsStarted,
		),
		prsCreated: mergeCounter(
			base?.prsCreated,
			local.prsCreated,
			remote.prsCreated,
		),
		activeMs: mergeCounter(base?.activeMs, local.activeMs, remote.activeMs),
		since:
			sinceCandidates.length > 0
				? Math.min(...sinceCandidates)
				: (base?.since ?? local.since),
	};
}

export const durableAppStatsStorage =
	createReferenceAwareLocalStorage<PersistedAppStatsState>({
		convergeState: (base, local, remote) => ({
			stats: convergeAppStats(
				base?.stats ? normalizeAppStats(base.stats) : undefined,
				normalizeAppStats(local?.stats),
				normalizeAppStats(remote?.stats),
			),
		}),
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

/** Eagerly copies legacy `agent-ide.state.stats` into `agent-ide-stats` under
 * an atomic transaction before any `agent-ide` write strips the legacy field.
 * Concurrent upgrading windows safely no-op once the first commits while
 * updating `confirmedValue` so subsequent merges keep the migrated baseline. */
export async function migrateLegacyAppStatsIfNeeded(
	storage: Pick<Storage, "getItem"> | undefined = defaultStorage(),
): Promise<boolean> {
	if (isReadOnlyTauriWindow()) return false;
	const legacy = readLegacyStats(storage);
	if (!legacy) return false;
	return durableAppStatsStorage.transact(
		APP_STATS_STORE_NAME,
		(current) => {
			if (current?.state?.stats) {
				return { value: current, result: false };
			}
			return {
				value: {
					version: APP_STATS_STORE_VERSION,
					state: { stats: legacy },
				},
				result: true,
			};
		},
	);
}

/** Loads persisted stats from `agent-ide-stats`, falling back once to legacy
 * `agent-ide.state.stats` so upgrades preserve cumulative counters. */
export function readInitialAppStats(
	storage: Pick<Storage, "getItem"> | undefined = defaultStorage(),
): AppStats {
	const browserStorage = defaultStorage();
	try {
		if (browserStorage && storage === browserStorage) {
			// Only call durableAppStatsStorage.getItem when the dedicated key exists;
			// otherwise leave localAncestorKnown=false so migrateLegacyAppStatsIfNeeded's
			// transact sets confirmedValue as the merge baseline across all upgrading windows.
			if (browserStorage.getItem(APP_STATS_STORE_NAME) !== null) {
				const stored = durableAppStatsStorage.getItem(APP_STATS_STORE_NAME);
				if (stored && typeof stored === "object" && "state" in stored) {
					const state = (stored as { state?: { stats?: unknown } }).state;
					if (state?.stats) return normalizeAppStats(state.stats);
				}
			}
		} else if (storage) {
			const raw = storage.getItem(APP_STATS_STORE_NAME);
			if (raw) {
				const parsed = JSON.parse(raw) as { state?: { stats?: unknown } };
				if (parsed?.state?.stats) return normalizeAppStats(parsed.state.stats);
			}
		}
	} catch {
		// Fall through to legacy migration or fresh defaults.
	}
	const legacy = readLegacyStats(storage);
	if (legacy) {
		if (browserStorage && storage === browserStorage) {
			void migrateLegacyAppStatsIfNeeded(browserStorage).catch(() => {});
		}
		return legacy;
	}
	return normalizeAppStats(undefined);
}

/** Persists a stats update into the tiny dedicated `agent-ide-stats` key. */
export function persistAppStats(stats: AppStats): void {
	durableAppStatsStorage.setItem(APP_STATS_STORE_NAME, {
		version: APP_STATS_STORE_VERSION,
		state: { stats },
	});
}

/** Reconciles any pending local stats write and rehydrates via `getItem` in the
 * same step so `localAncestorValue` stays aligned with remote storage (avoiding
 * double-counted deltas on subsequent cross-window bumps). */
export async function rehydrateAppStatsFromDurableStorage(
	apply: (stats: AppStats) => void,
): Promise<void> {
	await rehydrateFromDurableStorage(
		durableAppStatsStorage,
		APP_STATS_STORE_NAME,
		() => {
			const stored = durableAppStatsStorage.getItem(APP_STATS_STORE_NAME);
			if (stored && typeof stored === "object" && "state" in stored) {
				const state = (stored as { state?: { stats?: unknown } }).state;
				if (state?.stats) apply(normalizeAppStats(state.stats));
			}
		},
	);
}
