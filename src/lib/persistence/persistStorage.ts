import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { PersistStorage, StorageValue } from "zustand/middleware";
import { t } from "@/lib/i18n";
import {
	clientStorage,
	flushClientStorage,
	isNativeClientStorageActive,
	setGranularAppStateValue,
} from "@/lib/persistence/clientStorage";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import {
	convergePersistedStorageValues,
	type DurableStateConvergence,
	type DurableWriteCoordinator,
	durableWriteCoordinator,
} from "@/lib/persistence/durableWriteCoordinator";
import {
	hasUserData,
	isEmptyPersistedState,
} from "@/lib/persistence/emptyStateGuard";
import type { PersistedAppState } from "@/lib/persistence/persistedAppState";
import { reportPersistenceStatus } from "@/lib/persistence/persistenceStatus";
import { currentWindowRole } from "@/lib/workspace/window/windowRole";

const RETIRED_INTERACTION_INBOX_PROJECTION_KEY =
	"dure-interaction-inbox-projection-v1";

/** Removes the browser-only cache left by the retired Decision Inbox. */
export function removeRetiredInteractionInboxProjection(
	storage: Pick<Storage, "removeItem"> = clientStorage,
): void {
	try {
		storage.removeItem(RETIRED_INTERACTION_INBOX_PROJECTION_KEY);
	} catch {
		// A retired cache must never block app startup when storage is unavailable.
	}
}

function shallowReferenceEqual(
	left: Record<string, unknown> | undefined,
	right: Record<string, unknown>,
): boolean {
	if (!left) return false;
	const leftKeys = Object.keys(left);
	const rightKeys = Object.keys(right);
	return (
		leftKeys.length === rightKeys.length &&
		rightKeys.every((key) => Object.is(left[key], right[key]))
	);
}

/**
 * Zustand persist invokes storage after every store update, including updates
 * excluded by partialize. Compare the durable slice by member reference before
 * JSON serialization so runtime-only activity never rewrites localStorage.
 */
interface DurableStorageTransaction<S, R> {
	readonly value: StorageValue<S> | null;
	readonly result: R;
}

export interface ReferenceAwarePersistStorage<S extends Record<string, unknown>>
	extends PersistStorage<S, void> {
	flush(): Promise<void>;
	pendingProjectionId(): number | null;
	/** Whether the last hydration could read the saved data, including a fresh store. */
	hydrationReadable(): boolean;
	reconcile(name: string): Promise<void>;
	freezeProjectionAncestor(): () => void;
	/**
	 * Called when the store could not adopt the stored value (a migrate or
	 * merge threw). The store then holds its defaults, and zustand would write
	 * them over the saved data on the next update. Keep a copy of the stored
	 * value and refuse this realm's projection writes until a later hydration
	 * succeeds.
	 */
	quarantineHydrationFailure(name: string, error: unknown): void;
	read<R>(
		name: string,
		reader: (current: StorageValue<S> | null) => R,
	): Promise<R>;
	/**
	 * `read` for a question asked many times a second. The stored text is read
	 * every time, so no write is missed, but `reader` works its answer out
	 * again only when that text has changed. Its calls share one answer, so
	 * pass the same function each time and do not change what it returned.
	 */
	query<R>(
		name: string,
		reader: (current: StorageValue<S> | null) => R,
	): Promise<R>;
	transact<R>(
		name: string,
		mutation: (
			current: StorageValue<S> | null,
		) => DurableStorageTransaction<S, R>,
	): Promise<R>;
}

/**
 * Reads a store again from storage, after saving what this window changed and
 * has not saved yet (merged with what is stored), so that the read does not
 * drop it. A change made while that was being saved is saved too. A save that
 * fails ends it without a read; a round that saved nothing lets the read go
 * ahead all the same. `rehydrate` starts in the same step as the last look for
 * a change, so none can come in between.
 */
export async function rehydrateFromDurableStorage(
	storage: {
		reconcile(name: string): Promise<void>;
		pendingProjectionId?(): number | null;
	},
	name: string,
	rehydrate: () => unknown,
): Promise<void> {
	let previousPendingId: number | null = null;
	for (;;) {
		await storage.reconcile(name);
		const pendingId = storage.pendingProjectionId?.() ?? null;
		if (pendingId === null || pendingId === previousPendingId) break;
		previousPendingId = pendingId;
	}
	await rehydrate();
}

interface ReferenceAwareLocalStorageOptions<S extends Record<string, unknown>> {
	readonly coordinator?: DurableWriteCoordinator;
	readonly storage?: Pick<Storage, "getItem" | "setItem" | "removeItem">;
	readonly convergeState?: DurableStateConvergence<S>;
	readonly onCommitted?: (name: string) => void;
	readonly userClearFlag?: () => boolean;
}

interface ParsedStoredValue<S> {
	readonly value: StorageValue<S> | null;
	readonly corrupt: boolean;
}

interface LocalProjection<S> {
	readonly id: number;
	readonly barrierEpoch: number;
	readonly value: StorageValue<S> | null;
	readonly serialized: string | null;
	readonly ancestorFrozen: boolean;
	ancestorValue: StorageValue<S> | null;
	ancestorSerialized: string | null;
	ancestorKnown: boolean;
}

function parseStoredValue<S>(raw: string): ParsedStoredValue<S> {
	try {
		return {
			value: JSON.parse(raw) as StorageValue<S>,
			corrupt: false,
		};
	} catch {
		return { value: null, corrupt: true };
	}
}

function recoverCorruptStoredValue(
	name: string,
	raw: string,
	storage: Pick<Storage, "setItem" | "removeItem">,
	onCommitted: (name: string) => void,
): void {
	try {
		storage.setItem(`${name}:corrupt-backup`, raw);
		storage.removeItem(name);
		onCommitted(name);
		reportPersistenceStatus(
			"error",
			t("persistence.recovery.corruptBackupKept", { name }),
		);
	} catch (error) {
		reportPersistenceStatus(
			"error",
			t("persistence.recovery.failed", { error: String(error) }),
		);
		throw error;
	}
}

/** A Tauri window whose URL names a secondary role. Outside Tauri, or when
 *  the URL cannot be read, the writer counts as the main window. */
function isSecondaryTauriWindow(): boolean {
	try {
		return (
			typeof window !== "undefined" &&
			"__TAURI_INTERNALS__" in window &&
			currentWindowRole().kind !== "main"
		);
	} catch {
		return false;
	}
}

/** The quick message box's window (#3098) keeps nothing: it reads what the
 * app saved and writes none of it back, so no store it loads can commit over
 * what a full window saved. */
export function isReadOnlyTauriWindow(): boolean {
	try {
		return (
			typeof window !== "undefined" &&
			"__TAURI_INTERNALS__" in window &&
			currentWindowRole().kind === "quickMessage"
		);
	} catch {
		return false;
	}
}

function currentWindowLabel(): string {
	if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
		return "non-tauri";
	}
	try {
		return getCurrentWebviewWindow().label;
	} catch {
		return "unknown";
	}
}

const REJECTED_EMPTY_COPIES = 4;

/** Keeps the newest rejected empty writes for inspection in a fixed ring of
 * slots. Each copy holds two full states, so an unbounded history could fill
 * the storage every durable write depends on. */
export function recordRejectedEmptyWrite(
	storage: Pick<Storage, "getItem" | "setItem" | "removeItem">,
	name: string,
	record: Record<string, unknown>,
): void {
	const prefix = `${name}:rejected-empty:secondary:`;
	const next = Number(storage.getItem(`${prefix}next`));
	const slot =
		Number.isSafeInteger(next) && next >= 0 ? next % REJECTED_EMPTY_COPIES : 0;
	storage.setItem(`${prefix}${slot}`, JSON.stringify(record));
	storage.setItem(`${prefix}next`, String((slot + 1) % REJECTED_EMPTY_COPIES));
	pruneTimestampedRejectedEmptyCopies(storage, prefix);
}

/** Earlier builds wrote one key per rejected write, named by its timestamp. */
function pruneTimestampedRejectedEmptyCopies(
	storage: Pick<Storage, "removeItem">,
	prefix: string,
): void {
	const iterable =
		storage === clientStorage
			? clientStorage
			: typeof localStorage !== "undefined" && storage === localStorage
				? localStorage
				: undefined;
	if (!iterable) return;
	const timestamped: string[] = [];
	for (let index = 0; index < iterable.length; index += 1) {
		const key = iterable.key(index);
		if (
			key?.startsWith(prefix) &&
			/\d{4}-\d\d-\d\dT/.test(key.slice(prefix.length))
		) {
			timestamped.push(key);
		}
	}
	for (const key of timestamped) storage.removeItem(key);
}

export function createReferenceAwareLocalStorage<
	S extends Record<string, unknown>,
>(
	options: ReferenceAwareLocalStorageOptions<S> = {},
): ReferenceAwarePersistStorage<S> {
	const coordinator = options.coordinator ?? durableWriteCoordinator;
	const storage = options.storage ?? clientStorage;
	const usesNativeStorage = () =>
		storage === clientStorage && isNativeClientStorageActive();
	const convergeState = options.convergeState;
	const userClearFlag = options.userClearFlag ?? (() => false);
	const notifyCommitted = (name: string): void => {
		try {
			options.onCommitted?.(name);
		} catch {
			// The durable write already committed; notification is best effort.
		}
	};
	const failureScope = {};
	/** This window reads the stored values and writes none: no projection is
	 * ever dirty, so reconcile and flush only read. */
	const readOnly = isReadOnlyTauriWindow();
	let lastObservedValue: StorageValue<S> | null = null;
	let lastObservedSerialized: string | null = null;
	let confirmedValue: StorageValue<S> | null = null;
	let confirmedSerialized: string | null = null;
	let confirmedKnown = false;
	let localAncestorValue: StorageValue<S> | null = null;
	let localAncestorSerialized: string | null = null;
	let localAncestorKnown = false;
	let nextProjectionId = 0;
	let barrierEpoch = 0;
	let dirtyProjection: LocalProjection<S> | null = null;
	let dirtyProjectionStatus: "pending" | "failed" | null = null;
	let projectionAncestorHolds = 0;
	let frozenAncestorValue: StorageValue<S> | null = null;
	let frozenAncestorSerialized: string | null = null;
	let frozenAncestorKnown = false;
	let hydrationQuarantined = false;
	let hydrationReadable = false;
	let hydrationQuarantineMessage = "";
	const answers = new WeakMap<
		(current: StorageValue<S> | null) => unknown,
		{ name: string; serialized: string | null; answer: unknown }
	>();

	const readStoredValue = (
		name: string,
	): { value: StorageValue<S> | null; serialized: string | null } => {
		const serialized = storage.getItem(name);
		if (!serialized) return { value: null, serialized: null };
		const parsed = parseStoredValue<S>(serialized);
		if (parsed.corrupt) {
			recoverCorruptStoredValue(name, serialized, storage, notifyCommitted);
			return { value: null, serialized: null };
		}
		return { value: parsed.value, serialized };
	};

	const commitProjection = async (
		name: string,
		candidate: LocalProjection<S>,
	): Promise<void> => {
		const remote = readStoredValue(name);
		let committed = candidate.value;
		let serialized = candidate.serialized;
		const remoteIsAncestor = candidate.ancestorKnown
			? remote.serialized === candidate.ancestorSerialized
			: remote.serialized === null;
		if (!remoteIsAncestor && remote.serialized !== candidate.serialized) {
			const ancestor = candidate.ancestorSerialized
				? (JSON.parse(candidate.ancestorSerialized) as StorageValue<S>)
				: candidate.ancestorValue;
			const local = candidate.serialized
				? (JSON.parse(candidate.serialized) as StorageValue<S>)
				: null;
			committed = convergePersistedStorageValues(
				ancestor,
				local,
				remote.value,
				convergeState,
			);
			serialized = committed ? JSON.stringify(committed) : null;
		}

		// Empty-over-non-empty guard: refuse to overwrite populated state with empty state
		// unless an explicit user-clear flag is set.
		//
		// FORENSIC NOTE (2026-10-19): macOS v0.2.52 data loss incident traced to secondary
		// window (window-fea75937... at 16:07:34 KST, window-f29ba8b4... at 16:10:18 KST)
		// failing hydration and writing empty defaults to shared agent-ide key, then window
		// sync propagating empty state to main. Secondary windows MUST NEVER be able to write
		// a destructive empty-over-non-empty projection.
		//
		// This guard only applies to the main "agent-ide" store, not to other stores.
		// Only block writes from secondary windows - main window writes are allowed with a warning.
		if (
			name === "agent-ide" &&
			!userClearFlag() &&
			serialized !== remote.serialized &&
			committed &&
			remote.value
		) {
			const candidateState = committed.state as unknown as PersistedAppState;
			const remoteState = remote.value.state as unknown as PersistedAppState;

			// Check if we're trying to write empty-over-non-empty
			const wouldOverwriteUserData =
				isEmptyPersistedState(candidateState) && hasUserData(remoteState);

			if (wouldOverwriteUserData) {
				// For secondary windows, BLOCK the write - they cannot be the authority
				// For main windows, ALLOW the write but log a warning (could be legitimate rollback)
				if (isSecondaryTauriWindow()) {
					reportPersistenceStatus(
						"error",
						t("persistence.guard.emptyOverNonEmpty", {
							name,
							defaultValue:
								"BLOCKED: Secondary window cannot overwrite populated state with empty state",
						}),
					);

					// Save the rejected empty candidate for inspection
					try {
						if (serialized !== null) {
							storage.setItem(`${name}:rejected-empty`, serialized);
						}
						recordRejectedEmptyWrite(storage, name, {
							windowLabel: currentWindowLabel(),
							timestamp: new Date().toISOString(),
							candidateState,
							remoteState,
						});
					} catch {
						// Best effort
					}

					// Keep the remote (populated) value - secondary windows never override main state
					confirmedValue = remote.value;
					confirmedSerialized = remote.serialized;
					confirmedKnown = true;
					return;
				} else {
					// Main window: allow but warn
					console.warn(
						`[persistStorage] Writing empty state over populated state in main window (${name}). ` +
							`This could be a legitimate rollback or a hydration issue.`,
						{ candidateState, remoteState },
					);
				}
			}
		}

		if (serialized !== remote.serialized) {
			if (serialized === null) {
				storage.removeItem(name);
			} else if (
				usesNativeStorage() &&
				name === DURABLE_APP_STORE_NAME &&
				committed &&
				setGranularAppStateValue(committed, serialized)
			) {
				// Stored granularly via setGranularAppStateValue.
			} else {
				storage.setItem(name, serialized);
			}
			if (usesNativeStorage()) {
				await flushClientStorage(name);
			}
			notifyCommitted(name);
		}
		confirmedValue = committed;
		confirmedSerialized = serialized;
		confirmedKnown = true;
	};

	const refreshProjectionAncestor = (candidate: LocalProjection<S>): void => {
		if (candidate.ancestorFrozen) return;
		candidate.ancestorValue = localAncestorKnown
			? localAncestorValue
			: confirmedValue;
		candidate.ancestorSerialized = localAncestorKnown
			? localAncestorSerialized
			: confirmedSerialized;
		candidate.ancestorKnown = localAncestorKnown || confirmedKnown;
	};

	const enqueueProjection = (
		name: string,
		candidate: LocalProjection<S>,
	): Promise<void> => {
		const superseded = () =>
			!candidate.ancestorFrozen &&
			dirtyProjection !== null &&
			dirtyProjection.id !== candidate.id &&
			dirtyProjection.barrierEpoch === candidate.barrierEpoch;
		return coordinator
			.run(
				name,
				async () => {
					refreshProjectionAncestor(candidate);
					await commitProjection(name, candidate);
					localAncestorValue = candidate.value;
					localAncestorSerialized = candidate.serialized;
					localAncestorKnown = true;
					if (dirtyProjection?.id === candidate.id) {
						dirtyProjection = null;
						dirtyProjectionStatus = null;
					}
					reportPersistenceStatus("saved");
				},
				{
					failureScope,
					failureDomain: "projection",
					clearsFailureDomains: ["projection", "corrupt-recovery"],
					shouldSkip: superseded,
				},
			)
			.catch((error) => {
				if (dirtyProjection?.id === candidate.id) {
					dirtyProjectionStatus = "failed";
				}
				refreshProjectionAncestor(candidate);
				reportPersistenceStatus("error", String(error));
				throw error;
			});
	};

	const projectionFrom = (
		value: StorageValue<S> | null,
		serialized: string | null,
	): LocalProjection<S> => {
		const ancestorFrozen = projectionAncestorHolds > 0;
		return {
			id: ++nextProjectionId,
			barrierEpoch,
			value,
			serialized,
			ancestorFrozen,
			ancestorValue: ancestorFrozen
				? frozenAncestorValue
				: localAncestorKnown
					? localAncestorValue
					: confirmedValue,
			ancestorSerialized: ancestorFrozen
				? frozenAncestorSerialized
				: localAncestorKnown
					? localAncestorSerialized
					: confirmedSerialized,
			ancestorKnown: ancestorFrozen
				? frozenAncestorKnown
				: localAncestorKnown || confirmedKnown,
		};
	};

	return {
		hydrationReadable: () => hydrationReadable && !hydrationQuarantined,
		getItem: (name) => {
			barrierEpoch += 1;
			let raw: string | null;
			try {
				raw = storage.getItem(name);
			} catch (error) {
				// The store adopts its defaults when nothing can be read; refuse
				// its writes like a failed hydration until a later read succeeds.
				hydrationQuarantined = true;
				hydrationQuarantineMessage = String(error);
				reportPersistenceStatus("error", hydrationQuarantineMessage);
				return null;
			}
			// Every hydration starts with this read and reaches onRehydrateStorage
			// in the same synchronous chain, so a repeated failure quarantines
			// again before any write runs, and a successful one lifts it.
			hydrationQuarantined = false;
			confirmedKnown = true;
			if (!raw) {
				hydrationReadable = true;
				lastObservedValue = null;
				lastObservedSerialized = null;
				confirmedValue = null;
				confirmedSerialized = null;
				localAncestorValue = null;
				localAncestorSerialized = null;
				localAncestorKnown = true;
				dirtyProjection = null;
				dirtyProjectionStatus = null;
				return null;
			}
			const parsed = parseStoredValue<S>(raw);
			hydrationReadable = !parsed.corrupt;
			if (parsed.corrupt && !readOnly) {
				const corruptRaw = raw;
				void coordinator
					.run(
						name,
						() => {
							if (storage.getItem(name) !== corruptRaw) return;
							recoverCorruptStoredValue(
								name,
								corruptRaw,
								storage,
								notifyCommitted,
							);
						},
						{ failureScope, failureDomain: "corrupt-recovery" },
					)
					.catch((error) => reportPersistenceStatus("error", String(error)));
			}
			lastObservedValue = parsed.value;
			lastObservedSerialized = parsed.value ? raw : null;
			confirmedValue = parsed.value;
			confirmedSerialized = parsed.value ? raw : null;
			localAncestorValue = parsed.value;
			localAncestorSerialized = parsed.value ? raw : null;
			localAncestorKnown = true;
			dirtyProjection = null;
			dirtyProjectionStatus = null;
			return parsed.value;
		},
		setItem: (name, value) => {
			if (
				dirtyProjectionStatus !== "failed" &&
				lastObservedValue?.version === value.version &&
				shallowReferenceEqual(
					lastObservedValue?.state as Record<string, unknown> | undefined,
					value.state as Record<string, unknown>,
				)
			) {
				return;
			}
			if (readOnly) {
				// Held in memory for this window only.
				lastObservedValue = value;
				lastObservedSerialized = null;
				return;
			}
			if (hydrationQuarantined) {
				// Other stores' saves replace the shared status, so report each
				// refused durable change again rather than dropping it unseen.
				lastObservedValue = value;
				lastObservedSerialized = null;
				reportPersistenceStatus("error", hydrationQuarantineMessage);
				return;
			}
			let serialized: string;
			try {
				serialized = JSON.stringify(value);
			} catch (error) {
				reportPersistenceStatus("error", String(error));
				throw error;
			}
			// Rehydration normalizes a few nested objects, so references can differ
			// even when another window wrote identical durable content.
			if (dirtyProjection === null && serialized === lastObservedSerialized) {
				lastObservedValue = value;
				return;
			}
			const localProjection = projectionFrom(value, serialized);
			dirtyProjection = localProjection;
			dirtyProjectionStatus = "pending";
			lastObservedValue = value;
			lastObservedSerialized = serialized;
			reportPersistenceStatus("saving");
			void enqueueProjection(name, localProjection).catch(() => undefined);
		},
		removeItem: (name) => {
			if (readOnly) {
				lastObservedValue = null;
				lastObservedSerialized = null;
				return;
			}
			if (hydrationQuarantined) {
				reportPersistenceStatus("error", hydrationQuarantineMessage);
				return;
			}
			barrierEpoch += 1;
			const localProjection = projectionFrom(null, null);
			dirtyProjection = localProjection;
			dirtyProjectionStatus = "pending";
			lastObservedValue = null;
			lastObservedSerialized = null;
			reportPersistenceStatus("saving");
			void enqueueProjection(name, localProjection).catch(() => undefined);
		},
		flush: () => coordinator.flush(failureScope),
		pendingProjectionId: () =>
			dirtyProjection !== null && dirtyProjectionStatus === "pending"
				? dirtyProjection.id
				: null,
		reconcile: async (name) => {
			barrierEpoch += 1;
			const candidate = dirtyProjection;
			await coordinator.run(
				name,
				async () => {
					if (candidate && dirtyProjection?.id === candidate.id) {
						await commitProjection(name, candidate);
						localAncestorValue = candidate.value;
						localAncestorSerialized = candidate.serialized;
						localAncestorKnown = true;
						dirtyProjection = null;
						dirtyProjectionStatus = null;
					} else {
						const remote = readStoredValue(name);
						confirmedValue = remote.value;
						confirmedSerialized = remote.serialized;
						confirmedKnown = true;
					}
					reportPersistenceStatus("saved");
				},
				{
					failureScope,
					failureDomain: "projection",
					clearsFailureDomains: ["projection", "corrupt-recovery"],
					...(candidate ? {} : { turn: "read" as const }),
				},
			);
			await coordinator.flush(failureScope);
		},
		quarantineHydrationFailure: (name, error) => {
			hydrationQuarantined = true;
			dirtyProjection = null;
			dirtyProjectionStatus = null;
			hydrationQuarantineMessage = t("persistence.recovery.hydrationFailed", {
				name,
				error: String(error),
			});
			try {
				const backupName = `${name}:hydration-failed-backup`;
				const raw = storage.getItem(name);
				// Keep the first copy. A transaction may rewrite the stored value
				// between failures, and a later copy must not replace the original.
				if (!readOnly && raw && storage.getItem(backupName) === null) {
					storage.setItem(backupName, raw);
				}
			} catch {
				// The stored value itself is left untouched, so a failed copy loses nothing.
			}
			reportPersistenceStatus("error", hydrationQuarantineMessage);
		},
		freezeProjectionAncestor: () => {
			barrierEpoch += 1;
			if (projectionAncestorHolds === 0) {
				frozenAncestorValue = localAncestorKnown
					? localAncestorValue
					: confirmedValue;
				frozenAncestorSerialized = localAncestorKnown
					? localAncestorSerialized
					: confirmedSerialized;
				frozenAncestorKnown = localAncestorKnown || confirmedKnown;
			}
			projectionAncestorHolds += 1;
			let released = false;
			return () => {
				if (released) return;
				released = true;
				projectionAncestorHolds -= 1;
				if (projectionAncestorHolds === 0) {
					frozenAncestorValue = null;
					frozenAncestorSerialized = null;
					frozenAncestorKnown = false;
				}
			};
		},
		read: async (name, reader) => {
			barrierEpoch += 1;
			return coordinator.run(name, () => reader(readStoredValue(name).value), {
				failureScope,
				failureDomain: "read",
				turn: "read",
			});
		},
		query: async <R>(
			name: string,
			reader: (current: StorageValue<S> | null) => R,
		) => {
			barrierEpoch += 1;
			return coordinator.run(
				name,
				() => {
					const serialized = storage.getItem(name);
					const known = answers.get(reader);
					if (known?.name === name && known.serialized === serialized)
						return known.answer as R;
					const answer = reader(readStoredValue(name).value);
					answers.set(reader, { name, serialized, answer });
					return answer;
				},
				{ failureScope, failureDomain: "read", turn: "glance" },
			);
		},
		transact: async (name, mutation) => {
			barrierEpoch += 1;
			return coordinator.run(
				name,
				async () => {
					const remote = readStoredValue(name);
					const current = remote.value;
					const transaction = mutation(current);
					// A read-only window answers what was asked and commits nothing.
					if (readOnly) return transaction.result;
					const nextSerialized = transaction.value
						? JSON.stringify(transaction.value)
						: null;
					if (nextSerialized !== remote.serialized) {
						if (nextSerialized === null) {
							storage.removeItem(name);
						} else if (
							usesNativeStorage() &&
							name === DURABLE_APP_STORE_NAME &&
							transaction.value &&
							setGranularAppStateValue(transaction.value, nextSerialized)
						) {
							// Stored granularly via setGranularAppStateValue.
						} else {
							storage.setItem(name, nextSerialized);
						}
						if (usesNativeStorage()) {
							await flushClientStorage(name);
						}
						notifyCommitted(name);
					}
					confirmedValue = transaction.value;
					confirmedSerialized = nextSerialized;
					confirmedKnown = true;
					return transaction.result;
				},
				{
					failureScope,
					failureDomain: "transaction",
					...(readOnly ? { turn: "read" as const } : {}),
				},
			);
		},
	};
}
