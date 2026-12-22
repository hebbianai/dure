// Per-(backend, agent) remembered personal terminal panels for Work (#3327).
//
// Hmux remains the single session registry; this store remembers only which
// personal shell belongs to each Work conversation row (`rowKey`), coalesces
// concurrent/restored opens so a second shell is never created, discards and
// cleans up late responses after an explicit End, and preserves original
// server identity on route drops without ever falling back to a local shell.
import { create } from "zustand";
import { t } from "@/lib/i18n";
import { asRecord, errorMessage } from "@/lib/payloadGuards";
import {
	browserLocalStorage,
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import { windowSidebarScope } from "@/lib/sidebar/windowSidebarState";
import {
	createPersonalTerminalOwnerId,
	defaultWorkPersonalTerminalDriver,
	parseWorkPersonalTerminalRecord,
	reservePersonalTerminalSessionId,
	type WorkPersonalTerminalDriver,
	type WorkPersonalTerminalRecord,
	type WorkPersonalTerminalTarget,
} from "@/lib/work/workPersonalTerminal";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const STORAGE_KEY = "dure-main-window-work-personal-terminals";

interface WorkPersonalTerminalCreating {
	readonly target: WorkPersonalTerminalTarget;
	readonly generation: number;
}

export interface WorkPersonalTerminalState {
	readonly records: ReadonlyMap<string, WorkPersonalTerminalRecord>;
	readonly creating: ReadonlyMap<string, WorkPersonalTerminalCreating>;
	readonly errors: ReadonlyMap<string, string>;
	readonly ending: ReadonlySet<string>;
	/** Opens or reattaches the personal shell for `rowKey`. Coalesces
	 * concurrent calls so restoring a panel or double-clicking can never
	 * create a second shell. */
	open(
		rowKey: string,
		target: WorkPersonalTerminalTarget,
	): Promise<WorkPersonalTerminalRecord | undefined>;
	/** Explicitly ends only the person's personal shell for `rowKey` and never
	 * touches `guardAgentSessionId`. */
	end(
		rowKey: string,
		options?: {
			readonly guardAgentSessionId?: string;
			readonly sshHosts?: readonly SshHostConfig[];
		},
	): Promise<void>;
	/** Recovers a gone personal shell on its exact original computer and
	 * folder. Never opens a local fallback for a server shell. */
	recover(
		rowKey: string,
		options?: { readonly sshHosts?: readonly SshHostConfig[] },
	): Promise<WorkPersonalTerminalRecord | undefined>;
	/** Tracks the personal shell's current working directory as the user
	 * navigates inside it. */
	updateWorkingDirectory(rowKey: string, sessionId: string, cwd: string): void;
}

function restoredRecords(
	storage?: Storage,
): Map<string, WorkPersonalTerminalRecord> {
	const records = new Map<string, WorkPersonalTerminalRecord>();
	const raw = readPresentationItem(storage, STORAGE_KEY);
	if (!raw) return records;
	try {
		const parsed = asRecord(JSON.parse(raw));
		for (const [rowKey, value] of Object.entries(parsed ?? {})) {
			const record = parseWorkPersonalTerminalRecord(rowKey, value);
			if (record) records.set(rowKey, record);
		}
	} catch {
		// Damaged presentation state leaves personal shells unattached.
	}
	return records;
}

function serializeRecords(
	records: ReadonlyMap<string, WorkPersonalTerminalRecord>,
): string {
	const entries: Record<string, Omit<WorkPersonalTerminalRecord, "rowKey">> = {};
	for (const [rowKey, record] of records) {
		entries[rowKey] = {
			source: record.source,
			...(record.hostId ? { hostId: record.hostId } : {}),
			computerName: record.computerName,
			cwd: record.cwd,
			ownerId: record.ownerId,
			sessionId: record.sessionId,
			workspaceId: record.workspaceId,
			binding: record.binding,
		};
	}
	return JSON.stringify(entries);
}

export function createWorkPersonalTerminalStore(options?: {
	readonly storage?: Storage;
	readonly driver?: WorkPersonalTerminalDriver;
	readonly readSshHosts?: () => readonly SshHostConfig[];
}) {
	const storage = options?.storage;
	const driver = options?.driver ?? defaultWorkPersonalTerminalDriver;
	const readSshHosts =
		options?.readSshHosts ?? (() => useStore.getState().sshHosts);

	const inFlight = new Map<
		string,
		Promise<WorkPersonalTerminalRecord | undefined>
	>();
	const generationByRow = new Map<string, number>();

	const nextGeneration = (rowKey: string): number => {
		const next = (generationByRow.get(rowKey) ?? 0) + 1;
		generationByRow.set(rowKey, next);
		return next;
	};

	const currentGeneration = (rowKey: string): number =>
		generationByRow.get(rowKey) ?? 0;

	const startCreation = (
		rowKey: string,
		target: WorkPersonalTerminalTarget,
		set: (
			updater: (
				state: WorkPersonalTerminalState,
			) => Partial<WorkPersonalTerminalState>,
		) => void,
	): Promise<WorkPersonalTerminalRecord | undefined> => {
		const existingFlight = inFlight.get(rowKey);
		if (existingFlight) return existingFlight;

		if (target.source === "ssh") {
			const host = readSshHosts().find(
				(candidate) => candidate.id === target.hostId,
			);
			if (target.routeUnavailable || !host) {
				const message = t("work.side.terminal.serverUnavailable", {
					computer: target.computerName,
				});
				set((state) => {
					const errors = new Map(state.errors);
					errors.set(rowKey, message);
					return { errors };
				});
				return Promise.resolve(undefined);
			}
		}

		const generation = nextGeneration(rowKey);
		set((state) => {
			const creating = new Map(state.creating);
			creating.set(rowKey, { target, generation });
			const errors = new Map(state.errors);
			errors.delete(rowKey);
			return { creating, errors };
		});

		let run!: Promise<WorkPersonalTerminalRecord | undefined>;
		run = (async (): Promise<WorkPersonalTerminalRecord | undefined> => {
			const ownerId = createPersonalTerminalOwnerId();
			try {
				let record: WorkPersonalTerminalRecord;
				if (target.source === "local") {
					const created = await driver.createLocal({
						cwd: target.cwd,
						sessionId: reservePersonalTerminalSessionId(),
					});
					record = {
						rowKey,
						source: "local",
						computerName: target.computerName,
						cwd: created.cwd,
						ownerId,
						sessionId: created.sessionId,
						workspaceId: created.workspaceId,
						binding: created.binding,
					};
				} else {
					const created = await driver.createRemote({
						hostId: target.hostId,
						cwd: target.cwd,
						ownerId,
					});
					record = {
						rowKey,
						source: "ssh",
						hostId: target.hostId,
						computerName: created.hostName || target.computerName,
						cwd: created.cwd ?? target.cwd,
						ownerId,
						sessionId: created.sessionId,
						workspaceId: created.workspaceId,
						binding: created.binding,
					};
				}

				// Late response after an explicit End or newer recovery: discard and
				// clean up the orphaned session so a second shell never leaks.
				if (currentGeneration(rowKey) !== generation) {
					await driver.endShell(record, readSshHosts()).catch(() => {});
					return undefined;
				}

				set((state) => {
					const records = new Map(state.records);
					records.set(rowKey, record);
					const creating = new Map(state.creating);
					if (creating.get(rowKey)?.generation === generation) {
						creating.delete(rowKey);
					}
					const errors = new Map(state.errors);
					errors.delete(rowKey);
					return { records, creating, errors };
				});
				return record;
			} catch (error) {
				if (currentGeneration(rowKey) !== generation) {
					return undefined;
				}
				const message = errorMessage(error);
				set((state) => {
					const creating = new Map(state.creating);
					if (creating.get(rowKey)?.generation === generation) {
						creating.delete(rowKey);
					}
					const errors = new Map(state.errors);
					errors.set(rowKey, message);
					return { creating, errors };
				});
				return undefined;
			} finally {
				if (inFlight.get(rowKey) === run) {
					inFlight.delete(rowKey);
				}
			}
		})();

		inFlight.set(rowKey, run);
		return run;
	};

	const store = create<WorkPersonalTerminalState>()((set, get) => ({
		records: restoredRecords(storage),
		creating: new Map(),
		errors: new Map(),
		ending: new Set(),

		open: (rowKey, target) => {
			const existing = get().records.get(rowKey);
			if (existing) return Promise.resolve(existing);
			return startCreation(rowKey, target, set);
		},

		end: async (rowKey, endOptions) => {
			// Advance generation and detach any in-flight creation immediately so a
			// late response cleans up its orphaned shell without blocking a fresh open.
			nextGeneration(rowKey);
			inFlight.delete(rowKey);
			const record = get().records.get(rowKey);
			set((state) => {
				const creating = new Map(state.creating);
				creating.delete(rowKey);
				const errors = new Map(state.errors);
				errors.delete(rowKey);
				if (!record) return { creating, errors };
				// Detach the record before stopping so TerminalView unmounts
				// immediately (avoiding an exit-recovery flash and releasing any
				// live remote transport before remote graceful departure).
				const records = new Map(state.records);
				records.delete(rowKey);
				const ending = new Set(state.ending);
				ending.add(rowKey);
				return { records, creating, errors, ending };
			});
			if (!record) return;
			try {
				if (
					endOptions?.guardAgentSessionId &&
					record.sessionId === endOptions.guardAgentSessionId
				) {
					return;
				}
				const hosts = endOptions?.sshHosts ?? readSshHosts();
				await driver.endShell(record, hosts);
			} catch (error) {
				console.warn(
					`[work personal terminal] failed to end ${record.sessionId}: ${errorMessage(error)}`,
				);
			} finally {
				set((state) => {
					const ending = new Set(state.ending);
					ending.delete(rowKey);
					return { ending };
				});
			}
		},

		recover: async (rowKey, recoverOptions) => {
			const existing = get().records.get(rowKey);
			if (!existing) return undefined;
			const hosts = recoverOptions?.sshHosts ?? readSshHosts();
			if (existing.source === "ssh") {
				const hostId = existing.hostId;
				const host = hostId
					? hosts.find((candidate) => candidate.id === hostId)
					: undefined;
				if (!hostId || !host) {
					const message = t("work.side.terminal.serverUnavailable", {
						computer: existing.computerName,
					});
					set((state) => {
						const errors = new Map(state.errors);
						errors.set(rowKey, message);
						return { errors };
					});
					throw new Error(message);
				}
				const recovered = await startCreation(
					rowKey,
					{
						source: "ssh",
						hostId: host.id,
						computerName: host.name || host.host || existing.computerName,
						cwd: existing.cwd,
					},
					set,
				);
				if (!recovered) {
					throw new Error(
						get().errors.get(rowKey) ??
							t("work.side.terminal.serverUnavailable", {
								computer: existing.computerName,
							}),
					);
				}
				return recovered;
			}
			const recovered = await startCreation(
				rowKey,
				{
					source: "local",
					computerName: existing.computerName,
					cwd: existing.cwd,
				},
				set,
			);
			if (!recovered) {
				throw new Error(
					get().errors.get(rowKey) ?? t("terminal.failure.unavailable"),
				);
			}
			return recovered;
		},

		updateWorkingDirectory: (rowKey, sessionId, cwd) => {
			const trimmed = cwd.trim();
			if (!trimmed) return;
			set((state) => {
				const current = state.records.get(rowKey);
				if (
					!current ||
					current.sessionId !== sessionId ||
					current.cwd === trimmed
				) {
					return state;
				}
				const records = new Map(state.records);
				records.set(rowKey, { ...current, cwd: trimmed });
				return { records };
			});
		},
	}));

	if (storage) {
		let lastSerialized = serializeRecords(store.getState().records);
		store.subscribe(({ records }) => {
			const serialized = serializeRecords(records);
			if (serialized === lastSerialized) return;
			lastSerialized = serialized;
			writePresentationItem(storage, STORAGE_KEY, serialized);
		});
	}

	return store;
}

export const useWorkPersonalTerminalStore = createWorkPersonalTerminalStore({
	storage: windowSidebarScope() === "main" ? browserLocalStorage() : undefined,
});
