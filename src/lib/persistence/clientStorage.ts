// Unified client storage adapter backed by native SQLite in the desktop app
// (`src-tauri/src/client_storage.rs`) with transparent fallback to browser
// `localStorage` in tests, web dev, and mocked harnesses (#5271).
//
// Pre-boot (`bootstrapClientStorage` in `src/main.tsx` / `worktreeReleaseBootstrap.ts`)
// loads all rows into a synchronous in-memory mirror before Zustand stores
// hydrate, performs a one-time atomic migration from legacy WebKit `localStorage`,
// clears WebKit `localStorage` via `.clear()` (never `removeItem`, which triggers
// macOS WebKit's `SQLiteStorageArea` WAL checkpoint lock), and retains only the
// 6-byte `dure-boot-theme` hint for `bootSplash.ts`.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
	commitNativeClientStorage,
	listenNativeClientStorageChanged,
	loadAllNativeClientStorage,
	migrateNativeClientStorageFromWebview,
	type NativeClientStorageChangedEvent,
	type NativeClientStorageEntry,
	syncNativeClientStorageSince,
} from "@/lib/ipc/clientStorage";
import {
	APP_STATE_META_KEY,
	decomposeAppStateObject,
	diffGranularRows,
	isGranularAppStateKey,
	reassembleAppStateJson,
} from "@/lib/persistence/appStateGranularCodec";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import {
	BOOT_THEME_STORAGE_KEY,
	writeBootThemeHint,
} from "@/lib/workspace/boot/bootThemeHint";

const QUICK_MESSAGE_WINDOW_LABEL = "quick-message";
const MAX_KEY_UTF8_BYTES = 1024;
const MAX_MIGRATE_VALUE_UTF8_BYTES = 32 * 1024 * 1024;
const MAX_MIGRATE_TOTAL_UTF8_BYTES = 128 * 1024 * 1024;
const MAX_MIGRATE_ENTRIES = 50_000;

const utf8Encoder = new TextEncoder();

let nativeActive = false;
let nativeRevision = 0;
let bootstrapPromise: Promise<boolean> | undefined;
let stopNativeListener: (() => void) | undefined;

const rawRows = new Map<string, string>();
let assembledAppStateCache: string | null | undefined;
let commitChain: Promise<void> = Promise.resolve();
let inFlightCommits = 0;
let pendingPostCommitResync = false;
let needsFullResync = false;
let fullResyncEpoch = 0;
let syncGeneration = 0;
let latestSyncPromise: Promise<void> = Promise.resolve();

/** Keys written locally while one or more `syncClientStorageFromNative()` IPCs
 * are in flight, so resolving an older sync IPC never overwrites newer local
 * optimistic writes queued in `commitChain` without starving on unrelated keys. */
const activeSyncDirtyKeys = new Set<Set<string>>();

/** Latest commit promise per logical key (`agent-ide:v2:*` maps to `agent-ide`)
 * so `flushClientStorage(key)` isolates errors per store: an unrelated
 * best-effort write error never poisons `agent-ide`, and a subsequent unrelated
 * write never masks an `agent-ide` failure. */
const lastCommitByKey = new Map<string, Promise<void>>();

function inTauri(): boolean {
	if (typeof window === "undefined") return false;
	const internals = (window as unknown as Record<string, unknown>)
		.__TAURI_INTERNALS__;
	return typeof internals === "object" && internals !== null;
}

function currentWindowLabel(): string | undefined {
	if (!inTauri()) return undefined;
	try {
		return getCurrentWebviewWindow().label;
	} catch {
		return undefined;
	}
}

function isReadOnlyWindow(): boolean {
	if (!inTauri() || typeof window === "undefined") return false;
	if (currentWindowLabel() === QUICK_MESSAGE_WINDOW_LABEL) return true;
	try {
		return new URLSearchParams(window.location.search).has("quickMessage");
	} catch {
		return false;
	}
}

function browserLocalStorage(): Storage | undefined {
	try {
		return typeof globalThis.localStorage === "undefined"
			? undefined
			: globalThis.localStorage;
	} catch {
		return undefined;
	}
}

function isRetiredMigrationKey(key: string): boolean {
	return (
		key === BOOT_THEME_STORAGE_KEY ||
		key === "agent-ide-focus-ctx" ||
		key.startsWith("agent-ide:desktop-visibility-lease:") ||
		key.startsWith(`${DURABLE_APP_STORE_NAME}:rejected-empty`) ||
		key.endsWith(":write-number")
	);
}

function utf8ByteLength(value: string): number {
	return utf8Encoder.encode(value).length;
}

function extractThemeFromDoc(doc: unknown): unknown {
	if (doc === null || typeof doc !== "object") return undefined;
	const state = (doc as { state?: unknown }).state;
	if (state === null || typeof state !== "object") return undefined;
	const uiPrefs = (state as { uiPrefs?: unknown }).uiPrefs;
	if (uiPrefs === null || typeof uiPrefs !== "object") return undefined;
	return (uiPrefs as { theme?: unknown }).theme;
}

function extractThemeFromRows(rows: ReadonlyMap<string, string>): unknown {
	const metaRaw = rows.get(APP_STATE_META_KEY);
	if (metaRaw) {
		try {
			return extractThemeFromDoc(JSON.parse(metaRaw));
		} catch {
			return undefined;
		}
	}
	const appRaw = rows.get(DURABLE_APP_STORE_NAME);
	if (appRaw) {
		try {
			return extractThemeFromDoc(JSON.parse(appRaw));
		} catch {
			return undefined;
		}
	}
	return undefined;
}

/** Clears WebKit `localStorage` via `.clear()` (never `removeItem`, which
 * triggers macOS WebKit's `SQLiteStorageArea::getItemFromDatabase` WAL lock)
 * and keeps only the <= 6-byte `dure-boot-theme` hint for `bootSplash.ts`. */
function clearWebviewStorageKeepingBootTheme(
	webStorage: Storage | undefined,
	theme: unknown,
): void {
	if (!webStorage) return;
	try {
		webStorage.clear();
		writeBootThemeHint(theme, webStorage);
	} catch {
		// Best effort: native SQLite already holds the durable data.
	}
}

function webviewHasNonHintKeys(webStorage: Storage | undefined): boolean {
	if (!webStorage) return false;
	try {
		for (let i = 0; i < webStorage.length; i += 1) {
			const k = webStorage.key(i);
			if (k !== null && k !== BOOT_THEME_STORAGE_KEY) return true;
		}
	} catch {
		return false;
	}
	return false;
}

/** Reads legacy WebKit `localStorage` for one-time migration. Errors while
 * iterating WebKit storage intentionally propagate so a partial read never
 * marks migration complete or clears legacy data. Oversized or invalid legacy
 * keys are skipped with a warning so they cannot permanently brick upgrade. */
function collectLegacyWebviewEntries(webStorage: Storage | undefined): {
	entries: NativeClientStorageEntry[];
	theme: unknown;
} {
	const entryMap = new Map<string, string>();
	let theme: unknown;
	if (!webStorage) return { entries: [], theme };

	const hint = webStorage.getItem(BOOT_THEME_STORAGE_KEY);
	if (hint === "light" || hint === "dark" || hint === "system") {
		theme = hint;
	}
	const hasLegacyAppState = webStorage.getItem(DURABLE_APP_STORE_NAME) !== null;
	let totalBytes = 0;

	const tryAdd = (key: string, value: string): boolean => {
		const keyBytes = utf8ByteLength(key);
		if (keyBytes === 0 || keyBytes > MAX_KEY_UTF8_BYTES) {
			console.warn("[clientStorage] skipping legacy key with invalid length");
			return false;
		}
		const valueBytes = utf8ByteLength(value);
		if (valueBytes > MAX_MIGRATE_VALUE_UTF8_BYTES) {
			console.warn(
				`[clientStorage] skipping oversized legacy key "${key}" (${valueBytes} B)`,
			);
			return false;
		}
		const existing = entryMap.get(key);
		const deltaBytes =
			existing !== undefined
				? valueBytes - utf8ByteLength(existing)
				: keyBytes + valueBytes;
		if (
			(existing === undefined && entryMap.size >= MAX_MIGRATE_ENTRIES) ||
			totalBytes + deltaBytes > MAX_MIGRATE_TOTAL_UTF8_BYTES
		) {
			console.warn(
				`[clientStorage] migration budget exceeded; skipping legacy key "${key}"`,
			);
			return false;
		}
		entryMap.set(key, value);
		totalBytes += deltaBytes;
		return true;
	};

	// Migrate primary `agent-ide` first so its rows always fit within budget.
	const legacyAppRaw = webStorage.getItem(DURABLE_APP_STORE_NAME);
	if (legacyAppRaw !== null) {
		let decomposed = false;
		try {
			const parsed = JSON.parse(legacyAppRaw);
			const parsedTheme = extractThemeFromDoc(parsed);
			if (parsedTheme !== undefined) theme = parsedTheme;
			const granular = decomposeAppStateObject(parsed);
			if (granular) {
				for (const [gKey, gValue] of granular) {
					tryAdd(gKey, gValue);
				}
				decomposed = true;
			}
		} catch {
			// Keep unparseable legacy agent-ide raw so corrupt recovery runs.
		}
		if (!decomposed) {
			tryAdd(DURABLE_APP_STORE_NAME, legacyAppRaw);
		}
	}

	for (let i = 0; i < webStorage.length; i += 1) {
		const key = webStorage.key(i);
		if (
			key === null ||
			key === DURABLE_APP_STORE_NAME ||
			isRetiredMigrationKey(key)
		) {
			continue;
		}
		if (hasLegacyAppState && isGranularAppStateKey(key)) {
			// Ignore stray `agent-ide:v2:*` keys when canonical `agent-ide` exists.
			continue;
		}
		const value = webStorage.getItem(key);
		if (value === null) continue;
		tryAdd(key, value);
	}

	const entries: NativeClientStorageEntry[] = [];
	for (const [key, value] of entryMap) entries.push({ key, value });
	return { entries, theme };
}

function currentGranularRows(): Map<string, string> {
	const map = new Map<string, string>();
	for (const [key, value] of rawRows) {
		if (isGranularAppStateKey(key)) map.set(key, value);
	}
	return map;
}

function logicalKeys(): string[] {
	const keys: string[] = [];
	let hasGranularAppState = false;
	let hasRawAppState = false;
	for (const key of rawRows.keys()) {
		if (isGranularAppStateKey(key)) {
			if (key === APP_STATE_META_KEY) hasGranularAppState = true;
			continue;
		}
		if (key === DURABLE_APP_STORE_NAME) hasRawAppState = true;
		keys.push(key);
	}
	if (hasGranularAppState && !hasRawAppState) {
		keys.push(DURABLE_APP_STORE_NAME);
	}
	return keys;
}

function dispatchSyntheticStorageEvent(
	key: string,
	oldValue: string | null,
	newValue: string | null,
): void {
	if (typeof window === "undefined") return;
	try {
		window.dispatchEvent(
			new StorageEvent("storage", {
				key,
				oldValue,
				newValue,
			}),
		);
	} catch {
		// Fallback for environments where StorageEvent constructor rejects args.
		try {
			const event = new Event("storage") as StorageEvent;
			Object.defineProperties(event, {
				key: { value: key },
				oldValue: { value: oldValue },
				newValue: { value: newValue },
			});
			window.dispatchEvent(event);
		} catch {
			// Ignore if synthetic event dispatch is unavailable.
		}
	}
}

function applyRemoteDelta(
	set: readonly NativeClientStorageEntry[],
	del: readonly string[],
	dispatchEvents: boolean,
	protectedKeys?: ReadonlySet<string>,
): void {
	const changedLogical = new Map<
		string,
		{ oldValue: string | null; newValue: string | null }
	>();
	let appStateTouched = false;

	for (const key of del) {
		if (protectedKeys?.has(key)) continue;
		const existed = rawRows.has(key);
		const oldVal = rawRows.get(key) ?? null;
		if (!existed) continue;
		rawRows.delete(key);
		if (isGranularAppStateKey(key) || key === DURABLE_APP_STORE_NAME) {
			appStateTouched = true;
		} else if (!changedLogical.has(key)) {
			changedLogical.set(key, { oldValue: oldVal, newValue: null });
		} else {
			changedLogical.get(key)!.newValue = null;
		}
	}

	for (const entry of set) {
		if (protectedKeys?.has(entry.key)) continue;
		const oldVal = rawRows.get(entry.key) ?? null;
		if (oldVal === entry.value) continue;
		rawRows.set(entry.key, entry.value);
		if (
			isGranularAppStateKey(entry.key) ||
			entry.key === DURABLE_APP_STORE_NAME
		) {
			appStateTouched = true;
		} else if (!changedLogical.has(entry.key)) {
			changedLogical.set(entry.key, {
				oldValue: oldVal,
				newValue: entry.value,
			});
		} else {
			changedLogical.get(entry.key)!.newValue = entry.value;
		}
	}

	if (appStateTouched) {
		assembledAppStateCache = undefined;
		if (!isReadOnlyWindow()) {
			writeBootThemeHint(extractThemeFromRows(rawRows));
		}
	}

	if (!dispatchEvents) return;
	for (const [key, diff] of changedLogical) {
		dispatchSyntheticStorageEvent(key, diff.oldValue, diff.newValue);
	}
	if (appStateTouched) {
		// Peer app-state listeners (`followDurableStore`) only check `event.key`
		// and re-read under the coordinator; avoid eager full JSON reassembly here.
		dispatchSyntheticStorageEvent(DURABLE_APP_STORE_NAME, null, null);
	}
}

function replaceAllRows(
	entries: readonly NativeClientStorageEntry[],
	dispatchEvents: boolean,
	protectedKeys?: ReadonlySet<string>,
): void {
	const previous = new Map(rawRows);
	const next = new Map<string, string>();
	for (const entry of entries) next.set(entry.key, entry.value);

	const set: NativeClientStorageEntry[] = [];
	const del: string[] = [];
	for (const [key, value] of next) {
		if (protectedKeys?.has(key)) continue;
		if (previous.get(key) !== value) set.push({ key, value });
	}
	for (const key of previous.keys()) {
		if (protectedKeys?.has(key)) continue;
		if (!next.has(key)) del.push(key);
	}
	applyRemoteDelta(set, del, dispatchEvents, protectedKeys);
}

function recordDirtyKeysForActiveSyncs(
	set: readonly NativeClientStorageEntry[],
	del: readonly string[],
): void {
	if (activeSyncDirtyKeys.size === 0) return;
	for (const bucket of activeSyncDirtyKeys) {
		for (const entry of set) bucket.add(entry.key);
		for (const key of del) bucket.add(key);
	}
}

function enqueueNativeCommit(
	logicalKey: string,
	set: readonly NativeClientStorageEntry[],
	del: readonly string[],
): void {
	if (set.length === 0 && del.length === 0) return;
	if (isReadOnlyWindow()) return;

	recordDirtyKeysForActiveSyncs(set, del);
	inFlightCommits += 1;
	const run = async () => {
		try {
			const receipt = await commitNativeClientStorage(set, del);
			if (receipt && typeof receipt.revision === "number") {
				if (receipt.changed && receipt.revision === nativeRevision + 1) {
					nativeRevision = receipt.revision;
				} else if (receipt.revision > nativeRevision) {
					// Either a peer committed before us (`revision > nativeRevision + 1`),
					// or our batch was a no-op (`!changed`) while a peer already advanced
					// `revision`. Do not advance `nativeRevision` past unseen peer changes.
					pendingPostCommitResync = true;
				}
			}
		} catch (error) {
			needsFullResync = true;
			fullResyncEpoch += 1;
			pendingPostCommitResync = true;
			throw error;
		} finally {
			inFlightCommits = Math.max(0, inFlightCommits - 1);
			if (pendingPostCommitResync && inFlightCommits === 0) {
				pendingPostCommitResync = false;
				queueMicrotask(() => {
					void syncClientStorageFromNative().catch(() => {});
				});
			}
		}
	};
	const commitPromise = commitChain.then(run, run);
	// Never leave an unhandled rejection if a fire-and-forget caller doesn't flush.
	commitPromise.catch(() => {});
	commitChain = commitPromise.catch(() => {});
	lastCommitByKey.set(logicalKey, commitPromise);
	void commitPromise.then(
		() => {
			if (lastCommitByKey.get(logicalKey) === commitPromise) {
				lastCommitByKey.delete(logicalKey);
			}
		},
		() => {
			// Retain failed commit promise until consumed by `flushClientStorage(key)`
			// or replaced by a subsequent write to the same key.
		},
	);
}

function handlePeerChangedEvent(event: NativeClientStorageChangedEvent): void {
	if (!nativeActive) return;
	const ownLabel = currentWindowLabel();
	if (ownLabel && event.sourceWindowLabel === ownLabel) return;
	if (
		needsFullResync ||
		inFlightCommits > 0 ||
		event.reload ||
		event.revision > nativeRevision + 1
	) {
		void syncClientStorageFromNative();
		return;
	}
	if (event.revision <= nativeRevision) return;
	nativeRevision = event.revision;
	applyRemoteDelta(event.set, event.delete, true);
}

/** True once native SQLite client storage has bootstrapped in Tauri. */
export function isNativeClientStorageActive(): boolean {
	return nativeActive;
}

/** Waits for queued native SQLite commits to finish. When `key` is provided,
 * awaits only the latest commit for that logical store key so unrelated
 * best-effort write errors never poison durable stores (and vice versa). */
export async function flushClientStorage(key?: string): Promise<void> {
	if (!nativeActive) return;
	if (key !== undefined) {
		const pending = lastCommitByKey.get(key);
		if (!pending) return;
		try {
			await pending;
		} finally {
			if (lastCommitByKey.get(key) === pending) {
				lastCommitByKey.delete(key);
			}
		}
		return;
	}
	let observed: Promise<void>;
	do {
		observed = commitChain;
		await observed;
	} while (observed !== commitChain);
	const pendingEntries = [...lastCommitByKey.entries()];
	let firstError: unknown;
	let hasError = false;
	for (const [entryKey, pending] of pendingEntries) {
		try {
			await pending;
		} catch (error) {
			if (!hasError) {
				firstError = error;
				hasError = true;
			}
		} finally {
			if (lastCommitByKey.get(entryKey) === pending) {
				lastCommitByKey.delete(entryKey);
			}
		}
	}
	if (hasError) throw firstError;
}

/** Pulls any commits made by peer windows into the local synchronous mirror.
 * Overlapped calls await the newest in-flight sync so callers never see stale
 * pre-sync state, never regress `nativeRevision` past inline peer events, and
 * never overwrite keys modified locally while the sync IPC was in flight. */
export function syncClientStorageFromNative(): Promise<void> {
	if (!nativeActive) return Promise.resolve();
	const generation = ++syncGeneration;
	const run = (async () => {
		let observed: Promise<void>;
		do {
			observed = commitChain;
			await observed;
		} while (observed !== commitChain);
		if (generation !== syncGeneration) {
			return latestSyncPromise;
		}

		const dirtyDuringSync = new Set<string>();
		activeSyncDirtyKeys.add(dirtyDuringSync);
		try {
			if (needsFullResync) {
				const resyncEpochBeforeLoad = fullResyncEpoch;
				const snapshot = await loadAllNativeClientStorage();
				if (generation !== syncGeneration) {
					return latestSyncPromise;
				}
				if (!snapshot) return;
				if (snapshot.revision < nativeRevision) {
					// Peer events already advanced beyond this snapshot; pull latest.
					return syncClientStorageFromNative();
				}
				if (fullResyncEpoch === resyncEpochBeforeLoad) {
					needsFullResync = false;
				}
				nativeRevision = snapshot.revision;
				replaceAllRows(snapshot.entries, true, dirtyDuringSync);
				return;
			}

			const sync = await syncNativeClientStorageSince(nativeRevision);
			if (generation !== syncGeneration) {
				return latestSyncPromise;
			}
			if (!sync || sync.mode === "noop" || sync.revision <= nativeRevision) {
				return;
			}
			nativeRevision = sync.revision;
			if (sync.mode === "full") {
				replaceAllRows(sync.set, true, dirtyDuringSync);
			} else {
				applyRemoteDelta(sync.set, sync.delete, true, dirtyDuringSync);
			}
		} finally {
			activeSyncDirtyKeys.delete(dirtyDuringSync);
		}
	})();
	latestSyncPromise = run;
	return run;
}

/** Hydrates the synchronous in-memory mirror from native SQLite before the app
 * bundle imports `store.ts`. Runs one-time atomic migration from legacy WebKit
 * `localStorage` on upgrade, then clears WebKit `localStorage` via `.clear()`
 * keeping only the 6-byte `dure-boot-theme` hint. */
export function bootstrapClientStorage(): Promise<boolean> {
	if (bootstrapPromise) return bootstrapPromise;
	bootstrapPromise = (async () => {
		if (!inTauri()) return false;
		const snapshot = await loadAllNativeClientStorage();
		// Mocked harness (e.g. `tauri-mock.js`) returns `null`: fall back to localStorage.
		if (!snapshot || typeof snapshot !== "object") return false;

		const webStorage = browserLocalStorage();
		const readOnly = isReadOnlyWindow();

		rawRows.clear();
		assembledAppStateCache = undefined;

		if (!snapshot.migrated) {
			const legacy = collectLegacyWebviewEntries(webStorage);
			if (readOnly) {
				for (const entry of legacy.entries) rawRows.set(entry.key, entry.value);
				nativeRevision = snapshot.revision;
				nativeActive = true;
			} else {
				const receipt = await migrateNativeClientStorageFromWebview(
					legacy.entries,
				);
				if (!receipt || typeof receipt !== "object") return false;
				for (const entry of receipt.entries) rawRows.set(entry.key, entry.value);
				nativeRevision = receipt.revision;
				nativeActive = true;
				const finalTheme = extractThemeFromRows(rawRows) ?? legacy.theme;
				clearWebviewStorageKeepingBootTheme(webStorage, finalTheme);
			}
		} else {
			for (const entry of snapshot.entries) rawRows.set(entry.key, entry.value);
			nativeRevision = snapshot.revision;
			nativeActive = true;
			if (!readOnly) {
				const theme = extractThemeFromRows(rawRows);
				if (webviewHasNonHintKeys(webStorage)) {
					clearWebviewStorageKeepingBootTheme(webStorage, theme);
				} else if (theme !== undefined) {
					writeBootThemeHint(theme, webStorage);
				}
			}
		}

		stopNativeListener?.();
		stopNativeListener = undefined;
		void listenNativeClientStorageChanged(handlePeerChangedEvent)
			.then((stop) => {
				if (!nativeActive) {
					stop();
					return;
				}
				stopNativeListener = stop;
				// Close any startup gap between load_all and listener registration.
				void syncClientStorageFromNative().catch(() => {});
			})
			.catch((error) => {
				console.warn("[clientStorage] peer change listener unavailable", error);
			});

		return true;
	})().catch((error) => {
		bootstrapPromise = undefined;
		throw error;
	});
	return bootstrapPromise;
}

/** Fast granular write path for `agent-ide` when the caller already holds the
 * parsed `{ version, state }` object, writing only changed entity/layout rows
 * to SQLite instead of rewriting the full multi-megabyte workspace document. */
export function setGranularAppStateValue(
	doc: unknown,
	serialized?: string,
): boolean {
	if (!nativeActive) return false;
	const nextGranular = decomposeAppStateObject(doc);
	if (!nextGranular) return false;

	const prevGranular = currentGranularRows();
	const diff = diffGranularRows(prevGranular, nextGranular);
	if (needsFullResync) {
		diff.set = [...nextGranular].map(([key, value]) => ({ key, value }));
	}
	if (rawRows.has(DURABLE_APP_STORE_NAME)) {
		rawRows.delete(DURABLE_APP_STORE_NAME);
		diff.delete.push(DURABLE_APP_STORE_NAME);
	}
	for (const entry of diff.set) rawRows.set(entry.key, entry.value);
	for (const key of diff.delete) rawRows.delete(key);

	assembledAppStateCache = serialized;
	const theme = extractThemeFromDoc(doc);
	if (theme !== undefined && !isReadOnlyWindow()) writeBootThemeHint(theme);

	enqueueNativeCommit(DURABLE_APP_STORE_NAME, diff.set, diff.delete);
	return true;
}

/** Resets module state for unit tests. */
export function resetClientStorageForTest(): void {
	nativeActive = false;
	nativeRevision = 0;
	bootstrapPromise = undefined;
	stopNativeListener?.();
	stopNativeListener = undefined;
	rawRows.clear();
	assembledAppStateCache = undefined;
	commitChain = Promise.resolve();
	inFlightCommits = 0;
	pendingPostCommitResync = false;
	needsFullResync = false;
	fullResyncEpoch = 0;
	syncGeneration = 0;
	latestSyncPromise = Promise.resolve();
	activeSyncDirtyKeys.clear();
	lastCommitByKey.clear();
}

/** Synchronous `Storage`-compatible adapter used across the desktop frontend.
 * Backed by the native SQLite mirror in Tauri and transparently delegated to
 * `globalThis.localStorage` in unit tests, browser dev, and mock harnesses. */
export const clientStorage: Storage = {
	get length(): number {
		if (!nativeActive) return browserLocalStorage()?.length ?? 0;
		return logicalKeys().length;
	},
	key(index: number): string | null {
		if (!nativeActive) return browserLocalStorage()?.key(index) ?? null;
		return logicalKeys()[index] ?? null;
	},
	getItem(key: string): string | null {
		if (!nativeActive) return browserLocalStorage()?.getItem(key) ?? null;
		if (key === DURABLE_APP_STORE_NAME) {
			const raw = rawRows.get(DURABLE_APP_STORE_NAME);
			if (raw !== undefined) return raw;
			if (assembledAppStateCache === undefined) {
				assembledAppStateCache = reassembleAppStateJson(rawRows);
			}
			return assembledAppStateCache;
		}
		if (isGranularAppStateKey(key)) return null;
		return rawRows.get(key) ?? null;
	},
	setItem(key: string, value: string): void {
		if (!nativeActive) {
			browserLocalStorage()?.setItem(key, value);
			return;
		}
		if (key === DURABLE_APP_STORE_NAME) {
			try {
				const parsed = JSON.parse(value);
				if (setGranularAppStateValue(parsed, value)) return;
			} catch {
				// Fall through to raw storage for corrupt-recovery fixtures.
			}
			const toDelete = [...currentGranularRows().keys()];
			for (const gKey of toDelete) rawRows.delete(gKey);
			rawRows.set(DURABLE_APP_STORE_NAME, value);
			assembledAppStateCache = value;
			enqueueNativeCommit(
				DURABLE_APP_STORE_NAME,
				[{ key: DURABLE_APP_STORE_NAME, value }],
				toDelete,
			);
			return;
		}
		if (!needsFullResync && rawRows.get(key) === value) return;
		rawRows.set(key, value);
		enqueueNativeCommit(key, [{ key, value }], []);
	},
	removeItem(key: string): void {
		if (!nativeActive) {
			browserLocalStorage()?.removeItem(key);
			return;
		}
		if (key === DURABLE_APP_STORE_NAME) {
			const toDelete = [...currentGranularRows().keys()];
			if (rawRows.has(DURABLE_APP_STORE_NAME)) {
				toDelete.push(DURABLE_APP_STORE_NAME);
			}
			for (const gKey of toDelete) rawRows.delete(gKey);
			assembledAppStateCache = null;
			enqueueNativeCommit(DURABLE_APP_STORE_NAME, [], toDelete);
			return;
		}
		if (!needsFullResync && !rawRows.has(key)) return;
		rawRows.delete(key);
		enqueueNativeCommit(key, [], [key]);
	},
	clear(): void {
		if (!nativeActive) {
			browserLocalStorage()?.clear();
			return;
		}
		const toDelete = [...rawRows.keys()];
		rawRows.clear();
		assembledAppStateCache = null;
		lastCommitByKey.clear();
		enqueueNativeCommit("*", [], toDelete);
	},
};
