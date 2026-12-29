// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	NativeClientStorageChangedEvent,
	NativeClientStorageEntry,
} from "@/lib/ipc/clientStorage";
import { APP_STATE_META_KEY } from "@/lib/persistence/appStateGranularCodec";
import {
	bootstrapClientStorage,
	clientStorage,
	flushClientStorage,
	isNativeClientStorageActive,
	resetClientStorageForTest,
	setGranularAppStateValue,
	syncClientStorageFromNative,
} from "@/lib/persistence/clientStorage";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { DurableWriteCoordinator } from "@/lib/persistence/durableWriteCoordinator";
import { DurableWriteNumbers } from "@/lib/persistence/durableWriteNumbers";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { BOOT_THEME_STORAGE_KEY } from "@/lib/workspace/boot/bootThemeHint";

const ipcMocks = vi.hoisted(() => ({
	loadAll: vi.fn(),
	syncSince: vi.fn(),
	commit: vi.fn(),
	migrate: vi.fn(),
	listen: vi.fn(),
	windowLabel: "main",
}));

vi.mock("@/lib/ipc/clientStorage", () => ({
	loadAllNativeClientStorage: ipcMocks.loadAll,
	syncNativeClientStorageSince: ipcMocks.syncSince,
	commitNativeClientStorage: ipcMocks.commit,
	migrateNativeClientStorageFromWebview: ipcMocks.migrate,
	listenNativeClientStorageChanged: ipcMocks.listen,
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: ipcMocks.windowLabel }),
}));

function installTauriGlobal(): void {
	(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
}

function uninstallTauriGlobal(): void {
	delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
}

function makeLargeWorkspaceDoc(agentCount: number) {
	return {
		state: {
			uiPrefs: { theme: "light", sidebarWidth: 260 },
			activeDesktopId: "space-0",
			agents: Array.from({ length: agentCount }, (_, i) => ({
				id: `agent-${i}`,
				name: `Agent ${i}`,
				draftText: `draft-${i}-${"x".repeat(400)}`,
			})),
			layouts: {
				"space-0": { grid: { width: 1200, height: 800 } },
				"space-1": { grid: { width: 1400, height: 900 } },
			},
		},
		version: 16,
	};
}

function setSearch(search: string): void {
	window.history.replaceState({}, "", `/${search}`);
}

/** Full Web Storage stub (including `.length` and `.key(i)`) replacing the
 * minimal `src/test/setup.ts` stub for tests that exercise WebKit storage
 * enumeration and migration. */
function createFullWebStorage(): Storage {
	const data = new Map<string, string>();
	return {
		get length(): number {
			return data.size;
		},
		key(index: number): string | null {
			return [...data.keys()][index] ?? null;
		},
		getItem(key: string): string | null {
			return data.get(key) ?? null;
		},
		setItem(key: string, value: string): void {
			data.set(key, String(value));
		},
		removeItem(key: string): void {
			data.delete(key);
		},
		clear(): void {
			data.clear();
		},
	};
}

let previousLocalStorageDescriptor: PropertyDescriptor | undefined;

async function bootstrapAndDrainStartupSync(): Promise<boolean> {
	const ok = await bootstrapClientStorage();
	if (ok) {
		await vi.waitFor(() => {
			expect(ipcMocks.syncSince).toHaveBeenCalled();
		});
		ipcMocks.syncSince.mockClear();
	}
	return ok;
}

beforeEach(() => {
	previousLocalStorageDescriptor = Object.getOwnPropertyDescriptor(
		globalThis,
		"localStorage",
	);
	Object.defineProperty(globalThis, "localStorage", {
		configurable: true,
		value: createFullWebStorage(),
	});
	resetClientStorageForTest();
	uninstallTauriGlobal();
	setSearch("");
	localStorage.clear();
	vi.resetAllMocks();
	ipcMocks.windowLabel = "main";
	ipcMocks.listen.mockResolvedValue(() => {});
	ipcMocks.syncSince.mockResolvedValue({
		revision: 0,
		mode: "noop",
		set: [],
		delete: [],
	});
});

afterEach(() => {
	resetClientStorageForTest();
	uninstallTauriGlobal();
	setSearch("");
	vi.restoreAllMocks();
	if (previousLocalStorageDescriptor) {
		Object.defineProperty(
			globalThis,
			"localStorage",
			previousLocalStorageDescriptor,
		);
	}
});

describe("clientStorage", () => {
	it("falls back transparently to localStorage outside Tauri and when mocked null", async () => {
		expect(await bootstrapClientStorage()).toBe(false);
		expect(isNativeClientStorageActive()).toBe(false);

		clientStorage.setItem("plain-key", "plain-val");
		expect(localStorage.getItem("plain-key")).toBe("plain-val");
		expect(clientStorage.getItem("plain-key")).toBe("plain-val");

		// In mocked Tauri harnesses (e.g. tauri-mock.js), load_all returns null.
		resetClientStorageForTest();
		installTauriGlobal();
		ipcMocks.loadAll.mockResolvedValue(null);
		expect(await bootstrapClientStorage()).toBe(false);
		expect(isNativeClientStorageActive()).toBe(false);
	});

	it("migrates legacy WebKit localStorage atomically, calls clear() (never removeItem), and leaves only 6-byte boot theme hint", async () => {
		installTauriGlobal();
		const workspaceDoc = makeLargeWorkspaceDoc(5);
		const workspaceJson = JSON.stringify(workspaceDoc);
		localStorage.setItem(DURABLE_APP_STORE_NAME, workspaceJson);
		localStorage.setItem("agent-ide-stats", JSON.stringify({ totalSessions: 7 }));
		localStorage.setItem("agent-ide:write-number", "12");
		localStorage.setItem("agent-ide-focus-ctx", '{"agentId":"a"}');
		localStorage.setItem("agent-ide:desktop-visibility-lease:main", "1");

		const removeItemSpy = vi.spyOn(localStorage, "removeItem");
		const clearSpy = vi.spyOn(localStorage, "clear");

		ipcMocks.loadAll.mockResolvedValue({
			revision: 0,
			migrated: false,
			entries: [],
		});
		ipcMocks.migrate.mockImplementation(
			async (entries: NativeClientStorageEntry[]) => ({
				migrated: true,
				revision: 1,
				entries,
			}),
		);
		ipcMocks.syncSince.mockResolvedValue({
			revision: 1,
			mode: "noop",
			set: [],
			delete: [],
		});

		expect(await bootstrapClientStorage()).toBe(true);
		expect(isNativeClientStorageActive()).toBe(true);

		// Atomic migration decomposed agent-ide and excluded retired keys.
		expect(ipcMocks.migrate).toHaveBeenCalledTimes(1);
		const migratedEntries = ipcMocks.migrate.mock
			.calls[0][0] as NativeClientStorageEntry[];
		const migratedKeys = migratedEntries.map((entry) => entry.key);
		expect(migratedKeys).toContain(APP_STATE_META_KEY);
		expect(migratedKeys).toContain("agent-ide:v2:agent:agent-0");
		expect(migratedKeys).toContain("agent-ide-stats");
		expect(migratedKeys).not.toContain(DURABLE_APP_STORE_NAME);
		expect(migratedKeys).not.toContain("agent-ide:write-number");
		expect(migratedKeys).not.toContain("agent-ide-focus-ctx");
		expect(migratedKeys).not.toContain(
			"agent-ide:desktop-visibility-lease:main",
		);

		// WebKit WAL safety: cleared via `.clear()`, NEVER `removeItem()`.
		expect(clearSpy).toHaveBeenCalledTimes(1);
		expect(removeItemSpy).not.toHaveBeenCalled();

		// Only the tiny <= 6-byte boot theme hint remains in WebKit localStorage.
		expect(localStorage.length).toBe(1);
		expect(localStorage.key(0)).toBe(BOOT_THEME_STORAGE_KEY);
		expect(localStorage.getItem(BOOT_THEME_STORAGE_KEY)).toBe("light");
		expect(localStorage.getItem(BOOT_THEME_STORAGE_KEY)!.length).toBeLessThanOrEqual(
			6,
		);

		// Synchronous mirror serves exact round-tripped workspace & stats.
		expect(clientStorage.getItem(DURABLE_APP_STORE_NAME)).toBe(workspaceJson);
		expect(clientStorage.getItem("agent-ide-stats")).toBe(
			JSON.stringify({ totalSessions: 7 }),
		);
	});

	it("keeps read-only quickMessage windows from migrating, committing, or clearing localStorage", async () => {
		installTauriGlobal();
		setSearch("?quickMessage=1");
		const doc = makeLargeWorkspaceDoc(2);
		localStorage.setItem(DURABLE_APP_STORE_NAME, JSON.stringify(doc));

		const clearSpy = vi.spyOn(localStorage, "clear");
		const setItemSpy = vi.spyOn(localStorage, "setItem");

		ipcMocks.loadAll.mockResolvedValue({
			revision: 0,
			migrated: false,
			entries: [],
		});

		expect(await bootstrapClientStorage()).toBe(true);
		expect(ipcMocks.migrate).not.toHaveBeenCalled();
		expect(clearSpy).not.toHaveBeenCalled();
		expect(clientStorage.getItem(DURABLE_APP_STORE_NAME)).toBe(
			JSON.stringify(doc),
		);

		setItemSpy.mockClear();
		clientStorage.setItem("some-key", "blocked");
		await flushClientStorage("some-key");
		expect(ipcMocks.commit).not.toHaveBeenCalled();
		expect(setItemSpy).not.toHaveBeenCalled();
	});

	it("writes only 1 granular row out of 100 agents and 0 bytes to WebKit localStorage", async () => {
		installTauriGlobal();
		const doc = makeLargeWorkspaceDoc(100);
		let rev = 1;
		ipcMocks.loadAll.mockResolvedValue({
			revision: 0,
			migrated: false,
			entries: [],
		});
		ipcMocks.migrate.mockImplementation(
			async (entries: NativeClientStorageEntry[]) => ({
				migrated: true,
				revision: 1,
				entries,
			}),
		);
		ipcMocks.syncSince.mockResolvedValue({
			revision: 1,
			mode: "noop",
			set: [],
			delete: [],
		});
		ipcMocks.commit.mockImplementation(async () => ({
			revision: ++rev,
			changed: true,
		}));

		localStorage.setItem(DURABLE_APP_STORE_NAME, JSON.stringify(doc));
		await bootstrapClientStorage();

		const webSetSpy = vi.spyOn(localStorage, "setItem");
		const webRemoveSpy = vi.spyOn(localStorage, "removeItem");

		const updated = {
			...doc,
			state: {
				...doc.state,
				agents: doc.state.agents.map((a, idx) =>
					idx === 17 ? { ...a, draftText: "one edited draft" } : a,
				),
			},
		};
		expect(setGranularAppStateValue(updated, JSON.stringify(updated))).toBe(true);
		await flushClientStorage(DURABLE_APP_STORE_NAME);

		// Exactly 1 small row committed to SQLite (not the ~50 KB full workspace).
		expect(ipcMocks.commit).toHaveBeenCalledTimes(1);
		const [committedSet, committedDel] = ipcMocks.commit.mock.calls[0] as [
			NativeClientStorageEntry[],
			string[],
		];
		expect(committedDel).toEqual([]);
		expect(committedSet).toHaveLength(1);
		expect(committedSet[0].key).toBe("agent-ide:v2:agent:agent-17");
		expect(committedSet[0].value.length).toBeLessThan(256);

		// Zero WebKit localStorage writes because theme did not change.
		expect(webSetSpy).not.toHaveBeenCalled();
		expect(webRemoveSpy).not.toHaveBeenCalled();
	});

	it("delivers peer window commits via synthetic StorageEvent and ignores self events", async () => {
		installTauriGlobal();
		let peerHandler:
			| ((event: NativeClientStorageChangedEvent) => void)
			| undefined;
		ipcMocks.listen.mockImplementation(
			async (cb: (event: NativeClientStorageChangedEvent) => void) => {
				peerHandler = cb;
				return () => {};
			},
		);
		ipcMocks.loadAll.mockResolvedValue({
			revision: 3,
			migrated: true,
			entries: [{ key: "agent-ide-stats", value: '{"totalSessions":1}' }],
		});
		ipcMocks.syncSince.mockResolvedValue({
			revision: 3,
			mode: "noop",
			set: [],
			delete: [],
		});

		await bootstrapClientStorage();
		await Promise.resolve();

		const received: Array<{ key: string | null; newValue: string | null }> = [];
		const onStorage = (event: StorageEvent) => {
			received.push({ key: event.key, newValue: event.newValue });
		};
		window.addEventListener("storage", onStorage);
		try {
			// Self-originated event is ignored.
			peerHandler!({
				sourceWindowLabel: "main",
				revision: 4,
				reload: false,
				set: [{ key: "agent-ide-stats", value: '{"totalSessions":99}' }],
				delete: [],
			});
			expect(received).toHaveLength(0);

			// Peer window event updates mirror and dispatches synthetic StorageEvent.
			peerHandler!({
				sourceWindowLabel: "desk-2",
				revision: 4,
				reload: false,
				set: [{ key: "agent-ide-stats", value: '{"totalSessions":2}' }],
				delete: [],
			});
			expect(clientStorage.getItem("agent-ide-stats")).toBe(
				'{"totalSessions":2}',
			);
			expect(received).toEqual([
				{ key: "agent-ide-stats", newValue: '{"totalSessions":2}' },
			]);

			// Revision gap triggers sync_since recovery.
			ipcMocks.syncSince.mockResolvedValueOnce({
				revision: 7,
				mode: "delta",
				set: [{ key: "agent-ide-stats", value: '{"totalSessions":5}' }],
				delete: [],
			});
			peerHandler!({
				sourceWindowLabel: "desk-2",
				revision: 7,
				reload: false,
				set: [],
				delete: [],
			});
			await vi.waitFor(() => {
				expect(clientStorage.getItem("agent-ide-stats")).toBe(
					'{"totalSessions":5}',
				);
			});
		} finally {
			window.removeEventListener("storage", onStorage);
		}
	});

	it("skips :write-number keys in native mode and uses sync + flush instead", async () => {
		installTauriGlobal();
		let rev = 2;
		ipcMocks.loadAll.mockResolvedValue({
			revision: 2,
			migrated: true,
			entries: [],
		});
		ipcMocks.syncSince.mockResolvedValue({
			revision: 2,
			mode: "noop",
			set: [],
			delete: [],
		});
		ipcMocks.commit.mockImplementation(async () => ({
			revision: ++rev,
			changed: true,
		}));

		await bootstrapAndDrainStartupSync();

		const authority = {
			take: vi.fn(),
			newest: vi.fn(),
			unseen: vi.fn(),
		};
		const numbers = new DurableWriteNumbers({
			authority: () => authority,
		});
		const coordinator = new DurableWriteCoordinator(
			{ request: (_name, op) => Promise.resolve(op()) },
			numbers,
		);

		await coordinator.run("agent-ide-stats", () => {
			clientStorage.setItem("agent-ide-stats", '{"totalSessions":10}');
		});

		expect(ipcMocks.syncSince).toHaveBeenCalledTimes(1);
		expect(ipcMocks.commit).toHaveBeenCalledTimes(1);
		expect(authority.take).not.toHaveBeenCalled();
		expect(clientStorage.getItem("agent-ide-stats:write-number")).toBeNull();
	});

	it("isolates per-key commit errors and blocks persistStorage onCommitted when SQLite commit fails", async () => {
		installTauriGlobal();
		ipcMocks.loadAll.mockResolvedValue({
			revision: 1,
			migrated: true,
			entries: [],
		});
		ipcMocks.syncSince.mockResolvedValue({
			revision: 1,
			mode: "noop",
			set: [],
			delete: [],
		});
		await bootstrapClientStorage();

		// Unrelated best-effort key fails, then agent-ide commits cleanly:
		// unrelated error must NOT poison agent-ide!
		ipcMocks.commit.mockRejectedValueOnce(new Error("best-effort-failed"));
		ipcMocks.commit.mockResolvedValueOnce({ revision: 2, changed: true });
		ipcMocks.loadAll.mockResolvedValue({
			revision: 2,
			migrated: true,
			entries: [],
		});

		clientStorage.setItem("recent-ssh-host", "bad");
		clientStorage.setItem("agent-ide-stats", '{"totalSessions":3}');
		await expect(flushClientStorage("agent-ide-stats")).resolves.toBeUndefined();
		await expect(flushClientStorage("recent-ssh-host")).rejects.toThrow(
			"best-effort-failed",
		);

		// When agent-ide commit itself fails, persistStorage must NOT fire onCommitted.
		ipcMocks.commit.mockRejectedValueOnce(new Error("sqlite-disk-full"));
		const onCommitted = vi.fn();
		const coordinator = new DurableWriteCoordinator({
			request: (_name, op) => Promise.resolve(op()),
		});
		const persist = createReferenceAwareLocalStorage<{ count: number }>({
			coordinator,
			onCommitted,
		});

		persist.setItem(DURABLE_APP_STORE_NAME, {
			state: { count: 1 },
			version: 1,
		});
		await expect(persist.flush()).rejects.toThrow("sqlite-disk-full");
		expect(onCommitted).not.toHaveBeenCalled();
	});

	it("does not overwrite a newer local write when a sync IPC resolves mid-flight", async () => {
		installTauriGlobal();
		ipcMocks.loadAll.mockResolvedValue({
			revision: 5,
			migrated: true,
			entries: [{ key: "k", value: "v5" }],
		});
		ipcMocks.syncSince.mockResolvedValueOnce({
			revision: 5,
			mode: "noop",
			set: [],
			delete: [],
		});
		await bootstrapAndDrainStartupSync();

		let resolveFirstSync!: (val: unknown) => void;
		ipcMocks.syncSince.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolveFirstSync = resolve;
				}),
		);
		ipcMocks.commit.mockResolvedValueOnce({ revision: 7, changed: true });

		const syncPromise = syncClientStorageFromNative();
		// Wait until sync IPC is in flight, then perform a newer local write.
		await vi.waitFor(() => expect(resolveFirstSync).toBeTypeOf("function"));
		clientStorage.setItem("k", "local-v7");
		resolveFirstSync({
			revision: 6,
			mode: "delta",
			set: [{ key: "k", value: "stale-peer-v6" }],
			delete: [],
		});
		await syncPromise;

		expect(clientStorage.getItem("k")).toBe("local-v7");
	});

	it("does not advance nativeRevision on a no-op commit receipt and resyncs unseen peer changes", async () => {
		installTauriGlobal();
		ipcMocks.loadAll.mockResolvedValue({
			revision: 5,
			migrated: true,
			entries: [{ key: "k1", value: "old" }],
		});
		ipcMocks.syncSince.mockResolvedValueOnce({
			revision: 5,
			mode: "noop",
			set: [],
			delete: [],
		});
		await bootstrapAndDrainStartupSync();

		// Peer already committed rev 6 setting k1="same" and k2="from-peer".
		// Our commit of k1="same" is a SQLite no-op returning { revision: 6, changed: false }.
		ipcMocks.commit.mockResolvedValueOnce({ revision: 6, changed: false });
		ipcMocks.syncSince.mockResolvedValueOnce({
			revision: 6,
			mode: "delta",
			set: [
				{ key: "k1", value: "same" },
				{ key: "k2", value: "from-peer" },
			],
			delete: [],
		});

		clientStorage.setItem("k1", "same");
		await flushClientStorage("k1");
		await vi.waitFor(() => {
			expect(clientStorage.getItem("k2")).toBe("from-peer");
		});
		expect(ipcMocks.syncSince).toHaveBeenLastCalledWith(5);
	});

	it("ignores stale sync responses that resolve behind inline peer events and forces full resync after failed commit", async () => {
		installTauriGlobal();
		let peerHandler:
			| ((event: NativeClientStorageChangedEvent) => void)
			| undefined;
		ipcMocks.listen.mockImplementation(
			async (cb: (event: NativeClientStorageChangedEvent) => void) => {
				peerHandler = cb;
				return () => {};
			},
		);
		ipcMocks.loadAll.mockResolvedValue({
			revision: 5,
			migrated: true,
			entries: [{ key: "k", value: "v5" }],
		});
		ipcMocks.syncSince.mockResolvedValueOnce({
			revision: 5,
			mode: "noop",
			set: [],
			delete: [],
		});
		await bootstrapAndDrainStartupSync();

		// Start sync_since(5), then receive inline peer events for rev 6 and rev 7 before sync resolves with rev 6.
		let resolveSlowSync!: (val: unknown) => void;
		ipcMocks.syncSince.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolveSlowSync = resolve;
				}),
		);
		const syncPromise = syncClientStorageFromNative();
		await vi.waitFor(() => expect(resolveSlowSync).toBeTypeOf("function"));

		peerHandler!({
			sourceWindowLabel: "desk-2",
			revision: 6,
			reload: false,
			set: [{ key: "k", value: "v6" }],
			delete: [],
		});
		peerHandler!({
			sourceWindowLabel: "desk-2",
			revision: 7,
			reload: false,
			set: [{ key: "k", value: "v7" }],
			delete: [],
		});
		resolveSlowSync({
			revision: 6,
			mode: "delta",
			set: [{ key: "k", value: "v6" }],
			delete: [],
		});
		await syncPromise;
		expect(clientStorage.getItem("k")).toBe("v7");

		// If a local removeItem fails, retry is not skipped under needsFullResync
		// even before the background full resync completes.
		ipcMocks.commit.mockRejectedValueOnce(new Error("busy"));
		let resolveReload!: (val: unknown) => void;
		ipcMocks.loadAll.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolveReload = resolve;
				}),
		);
		clientStorage.removeItem("k");
		await expect(flushClientStorage("k")).rejects.toThrow("busy");
		// While full resync is still in flight (needsFullResync === true and
		// rawRows already dropped "k"), retrying removeItem("k") still commits.
		ipcMocks.commit.mockResolvedValueOnce({ revision: 9, changed: true });
		clientStorage.removeItem("k");
		await flushClientStorage("k");
		expect(ipcMocks.commit).toHaveBeenCalledTimes(2);
		resolveReload?.({
			revision: 9,
			migrated: true,
			entries: [{ key: "peer-only", value: "p8" }],
		});
	});

	it("handles concurrent migration loser, leftover crash-recovery keys, corrupt legacy agent-ide, and aborts on localStorage read failure", async () => {
		// 1. Partial localStorage iteration error aborts migration without clearing.
		installTauriGlobal();
		localStorage.setItem("k", "v");
		const clearSpy = vi.spyOn(localStorage, "clear");
		vi.spyOn(localStorage, "key").mockImplementation(() => {
			throw new Error("webkit storage unreadable");
		});
		ipcMocks.loadAll.mockResolvedValueOnce({
			revision: 0,
			migrated: false,
			entries: [],
		});
		await expect(bootstrapClientStorage()).rejects.toThrow(
			"webkit storage unreadable",
		);
		expect(ipcMocks.migrate).not.toHaveBeenCalled();
		expect(clearSpy).not.toHaveBeenCalled();
		vi.restoreAllMocks();

		// 2. Concurrent migration loser adopts winner entries and clears localStorage;
		//    retired rejected-empty keys are skipped; corrupt agent-ide stays raw.
		resetClientStorageForTest();
		installTauriGlobal();
		localStorage.clear();
		localStorage.setItem(DURABLE_APP_STORE_NAME, "{corrupt json");
		localStorage.setItem("agent-ide:rejected-empty:secondary:0", '{"huge":1}');
		const clearSpy2 = vi.spyOn(localStorage, "clear");
		const removeSpy2 = vi.spyOn(localStorage, "removeItem");
		ipcMocks.loadAll.mockResolvedValueOnce({
			revision: 0,
			migrated: false,
			entries: [],
		});
		ipcMocks.migrate.mockResolvedValueOnce({
			migrated: false,
			revision: 1,
			entries: [{ key: "winner-key", value: "winner-val" }],
		});
		ipcMocks.syncSince.mockResolvedValue({
			revision: 1,
			mode: "noop",
			set: [],
			delete: [],
		});
		expect(await bootstrapClientStorage()).toBe(true);
		const sent = ipcMocks.migrate.mock.calls[0][0] as NativeClientStorageEntry[];
		expect(sent.map((e) => e.key)).toEqual([DURABLE_APP_STORE_NAME]);
		expect(clientStorage.getItem("winner-key")).toBe("winner-val");
		expect(clearSpy2).toHaveBeenCalledTimes(1);
		expect(removeSpy2).not.toHaveBeenCalled();

		// 3. Post-migration crash recovery cleans up leftover non-hint keys via .clear().
		vi.restoreAllMocks();
		resetClientStorageForTest();
		installTauriGlobal();
		localStorage.setItem("leftover-legacy", "old");
		const clearSpy3 = vi.spyOn(localStorage, "clear");
		ipcMocks.loadAll.mockResolvedValueOnce({
			revision: 3,
			migrated: true,
			entries: [{ key: "durable", value: "ok" }],
		});
		expect(await bootstrapClientStorage()).toBe(true);
		expect(clearSpy3).toHaveBeenCalledTimes(1);
		expect(localStorage.getItem("leftover-legacy")).toBeNull();
		expect(localStorage.getItem(BOOT_THEME_STORAGE_KEY)).toBe("dark");

		// 4. quick-message label is read-only even without ?quickMessage query param.
		resetClientStorageForTest();
		installTauriGlobal();
		ipcMocks.windowLabel = "quick-message";
		ipcMocks.loadAll.mockResolvedValueOnce({
			revision: 3,
			migrated: true,
			entries: [{ key: "durable", value: "ok" }],
		});
		ipcMocks.commit.mockClear();
		expect(await bootstrapClientStorage()).toBe(true);
		clientStorage.setItem("durable", "blocked-by-label");
		await flushClientStorage("durable");
		expect(ipcMocks.commit).not.toHaveBeenCalled();
	});

	it("prevents new direct localStorage writes outside the approved boot/storage modules", () => {
		const srcRoot = path.resolve(process.cwd(), "src");
		const allowed = new Set([
			"src/lib/persistence/clientStorage.ts",
			"src/lib/workspace/boot/bootSplash.ts",
			"src/lib/workspace/boot/bootThemeHint.ts",
		]);
		const directCallPattern =
			/\blocalStorage\.(?:setItem|removeItem|clear)\s*\(/;
		const violations: string[] = [];

		function walk(dir: string): void {
			for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
				const full = path.join(dir, entry.name);
				if (entry.isDirectory()) {
					if (entry.name === "qa" || entry.name === "test") continue;
					walk(full);
					continue;
				}
				if (!/\.(?:ts|tsx)$/.test(entry.name) || /\.test\.tsx?$/.test(entry.name)) {
					continue;
				}
				const rel = path.relative(process.cwd(), full).split(path.sep).join("/");
				if (allowed.has(rel)) continue;
				const content = fs.readFileSync(full, "utf8");
				if (directCallPattern.test(content)) {
					violations.push(rel);
				}
			}
		}

		walk(srcRoot);
		expect(violations).toEqual([]);
	});
});
