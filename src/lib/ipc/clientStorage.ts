// IPC bridge for the desktop native SQLite client storage adapter
// (`src-tauri/src/client_storage.rs`, #5271).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const CLIENT_STORAGE_CHANGED_EVENT = "dure://client-storage/changed";

export interface NativeClientStorageEntry {
	readonly key: string;
	readonly value: string;
}

export interface NativeClientStorageDamageRecovery {
	readonly backupRestored: boolean;
	readonly quarantineFileName: string;
	readonly snapshotFileName?: string;
}

interface NativeClientStorageSnapshot {
	readonly revision: number;
	readonly migrated: boolean;
	readonly entries: readonly NativeClientStorageEntry[];
	readonly recoveredFromDamage?: NativeClientStorageDamageRecovery;
}

interface NativeClientStorageSync {
	readonly revision: number;
	readonly mode: "noop" | "delta" | "full";
	readonly set: readonly NativeClientStorageEntry[];
	readonly delete: readonly string[];
}

interface NativeClientStorageCommitReceipt {
	readonly revision: number;
	readonly changed: boolean;
}

interface NativeClientStorageMigrateReceipt {
	readonly migrated: boolean;
	readonly revision: number;
	readonly entries: readonly NativeClientStorageEntry[];
}

export interface NativeClientStorageChangedEvent {
	readonly sourceWindowLabel: string;
	readonly revision: number;
	readonly reload: boolean;
	readonly set: readonly NativeClientStorageEntry[];
	readonly delete: readonly string[];
}

export function loadAllNativeClientStorage(): Promise<NativeClientStorageSnapshot | null> {
	return invoke<NativeClientStorageSnapshot | null>("client_storage_load_all");
}

export function syncNativeClientStorageSince(
	sinceRevision: number,
): Promise<NativeClientStorageSync | null> {
	return invoke<NativeClientStorageSync | null>("client_storage_sync_since", {
		sinceRevision,
	});
}

export function commitNativeClientStorage(
	set: readonly NativeClientStorageEntry[],
	del: readonly string[],
): Promise<NativeClientStorageCommitReceipt | null> {
	return invoke<NativeClientStorageCommitReceipt | null>(
		"client_storage_commit",
		{
			set,
			delete: del,
		},
	);
}

export function migrateNativeClientStorageFromWebview(
	entries: readonly NativeClientStorageEntry[],
): Promise<NativeClientStorageMigrateReceipt | null> {
	return invoke<NativeClientStorageMigrateReceipt | null>(
		"client_storage_migrate_from_webview",
		{ entries },
	);
}

export function listenNativeClientStorageChanged(
	onChanged: (event: NativeClientStorageChangedEvent) => void,
): Promise<() => void> {
	return listen<NativeClientStorageChangedEvent>(
		CLIENT_STORAGE_CHANGED_EVENT,
		(event) => onChanged(event.payload),
	);
}
