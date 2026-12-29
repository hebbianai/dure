// Legacy WebKit `localStorage` inspection and one-time migration collection
// for native SQLite client storage (#5271).
//
// Legacy WebKit `localStorage` entries are intentionally left untouched (never
// cleared in this release) so users who roll back to an older version keep
// their pre-update Spaces and layouts. Only the <= 6-byte `dure-boot-theme`
// hint is updated in WebKit `localStorage`.
import {
	ensureLangLoaded,
	type LangSetting,
	resolveLang,
	setLang,
	t,
} from "@/lib/i18n";
import type {
	NativeClientStorageDamageRecovery,
	NativeClientStorageEntry,
} from "@/lib/ipc/clientStorage";
import {
	APP_STATE_META_KEY,
	decomposeAppStateObject,
	isGranularAppStateKey,
} from "@/lib/persistence/appStateGranularCodec";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { BOOT_THEME_STORAGE_KEY } from "@/lib/workspace/boot/bootThemeHint";

const MAX_KEY_UTF8_BYTES = 1024;
const MAX_MIGRATE_VALUE_UTF8_BYTES = 32 * 1024 * 1024;
const MAX_MIGRATE_TOTAL_UTF8_BYTES = 128 * 1024 * 1024;
const MAX_MIGRATE_ENTRIES = 50_000;

const utf8Encoder = new TextEncoder();

function utf8ByteLength(value: string): number {
	return utf8Encoder.encode(value).length;
}

/** Strict WebKit `localStorage` access for migration: never swallows access
 * errors, so an unreadable store is never treated as empty or marked migrated. */
export function readWebviewStorageStrict(): Storage | undefined {
	if (typeof globalThis.localStorage === "undefined") return undefined;
	const storage = globalThis.localStorage;
	void storage.length;
	return storage;
}

/** Ephemeral runtime keys that do not belong in the durable SQLite store. */
function isEphemeralRetiredKey(key: string): boolean {
	return (
		key === BOOT_THEME_STORAGE_KEY ||
		key === "agent-ide-focus-ctx" ||
		key.startsWith("agent-ide:desktop-visibility-lease:") ||
		key.endsWith(":write-number")
	);
}

export function extractThemeFromDoc(doc: unknown): unknown {
	if (doc === null || typeof doc !== "object") return undefined;
	const state = (doc as { state?: unknown }).state;
	if (state === null || typeof state !== "object") return undefined;
	const uiPrefs = (state as { uiPrefs?: unknown }).uiPrefs;
	if (uiPrefs === null || typeof uiPrefs !== "object") return undefined;
	return (uiPrefs as { theme?: unknown }).theme;
}

export function extractThemeFromRows(
	rows: ReadonlyMap<string, string>,
): unknown {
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

/** Reads legacy WebKit `localStorage` for one-time migration without modifying
 * or clearing it. Errors while iterating WebKit storage intentionally propagate
 * so a partial read never marks migration complete. When `skipAppState` is true
 * (e.g. a damaged SQLite database already restored a newer `agent-ide` copy
 * from `backups/app-state`), skips legacy `agent-ide` / `agent-ide:v2:*` and
 * collects only the remaining non-app-state keys. */
export function collectLegacyWebviewEntries(
	webStorage: Storage,
	options: { readonly skipAppState?: boolean } = {},
): {
	entries: NativeClientStorageEntry[];
	theme: unknown;
} {
	const entryMap = new Map<string, string>();
	let theme: unknown;
	const skipAppState = options.skipAppState === true;

	const hint = webStorage.getItem(BOOT_THEME_STORAGE_KEY);
	if (hint === "light" || hint === "dark" || hint === "system") {
		theme = hint;
	}
	// Read `agent-ide` at most once (and never when `skipAppState` is true) so
	// multi-MB blobs are not copied across WebKit storage twice.
	const legacyAppRaw = skipAppState
		? null
		: webStorage.getItem(DURABLE_APP_STORE_NAME);
	const hasLegacyAppState = legacyAppRaw !== null;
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

	// Migrate primary `agent-ide` first (unless a newer backup already holds it)
	// so its rows always fit within budget.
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
			isEphemeralRetiredKey(key)
		) {
			continue;
		}
		if ((skipAppState || hasLegacyAppState) && isGranularAppStateKey(key)) {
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

/** Loads the user's locale dictionary first so the database-damage recovery
 * notice renders in the person's language (not English fallback) and delivers
 * it to a persistent UI notifier that subsequent normal saves do not wipe. */
export async function announceClientStorageDamageRecovery(
	notice: NativeClientStorageDamageRecovery,
	language: LangSetting,
	notify: (message: string) => void,
): Promise<string> {
	const lang = resolveLang(language);
	try {
		await ensureLangLoaded(lang);
	} catch {
		// Fall back to already-loaded English copy if locale chunk fails.
	}
	setLang(lang);
	const message =
		notice.backupRestored && notice.snapshotFileName
			? t("persistence.recovery.databaseRestoredFromBackup", {
					quarantine: notice.quarantineFileName,
					snapshot: notice.snapshotFileName,
				})
			: t("persistence.recovery.databaseResetNoBackup", {
					quarantine: notice.quarantineFileName,
				});
	notify(message);
	return message;
}
