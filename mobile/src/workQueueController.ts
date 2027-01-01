/**
 * State, hub polling, detail loading, actions and durable Undo retries for the
 * phone's Waiting in line band (#4858). Kept free of Tauri globals so every
 * failure and race can be tested directly.
 */

import { asRecord } from "@/lib/payloadGuards";
import { newActionId } from "./actionId";
import type { HubSessions } from "./allSessions";
import { currentLanguage, t } from "./i18n";
import type { NewAnswer } from "./newAgent";
import type { Notice } from "./toast";
import {
	formatPhoneQueueWaitReason,
	hubOffersQueue,
	parsePhoneQueueDetail,
	parsePhoneQueueList,
	parsePhoneQueueRemove,
	parsePhoneQueueReorder,
	parsePhoneQueueStartNow,
	parsePhoneQueueUndo,
	parsePhoneQueueWaitReason,
	phoneQueueKey,
	type PendingPhoneQueueUndo,
	type PhoneComputerRoom,
	type PhoneQueuedEntry,
	type PhoneQueuedStartDetail,
	type PhoneQueuedStartSummary,
} from "./workQueue";

export const QUEUE_UNDO_TOAST_MS = 8_000;
const REFRESH_MIN_GAP_MS = 1_000;

export type QueueBusyAction = "startNow" | "up" | "first" | "remove";

export interface OpenPhoneQueueDetail {
	readonly entry: PhoneQueuedEntry;
	readonly detail?: PhoneQueuedStartDetail;
	readonly loading: boolean;
	readonly detailError?: string;
	readonly busy?: QueueBusyAction;
}

export interface WorkQueuePorts {
	readonly list: (hubId: string, input: { schemaVersion: 1 }) => Promise<NewAnswer<unknown>>;
	readonly get: (hubId: string, input: { schemaVersion: 1; queueId: string }) => Promise<NewAnswer<unknown>>;
	readonly startNow: (hubId: string, input: { schemaVersion: 1; queueId: string }) => Promise<NewAnswer<unknown>>;
	readonly reorder: (
		hubId: string,
		input: { schemaVersion: 1; queueId: string; move: "up" | "first" },
	) => Promise<NewAnswer<unknown>>;
	readonly remove: (hubId: string, input: { schemaVersion: 1; queueId: string }) => Promise<NewAnswer<unknown>>;
	readonly undo: (
		hubId: string,
		input: { schemaVersion: 1; idempotencyKey: string; undoToken: string },
	) => Promise<NewAnswer<unknown>>;
	readonly refreshHubs: () => Promise<void>;
	readonly showFolderQuestion: (hubId: string, operationId: string) => void;
	readonly report: (notice: string | Notice, ms?: number) => void;
	readonly error: (notice: string | Notice) => void;
	readonly changed: () => void;
	readonly now?: () => number;
	readonly createActionId?: () => string;
}

interface HubQueueSnapshot {
	readonly items: readonly PhoneQueuedStartSummary[];
	readonly room: PhoneComputerRoom | null;
}

interface OpenState {
	readonly key: string;
	readonly detail?: PhoneQueuedStartDetail;
	readonly loading: boolean;
	readonly detailError?: string;
	readonly busy?: QueueBusyAction;
}

interface InFlightRead {
	readonly epoch: number;
	readonly order: number;
	readonly promise: Promise<readonly PhoneQueuedStartSummary[] | null>;
}

export function createWorkQueueController(ports: WorkQueuePorts) {
	const now = () => ports.now?.() ?? Date.now();
	const createId = () => ports.createActionId?.() ?? newActionId();

	const snapshots = new Map<string, HubQueueSnapshot>();
	const lastReadAt = new Map<string, number>();
	const hubEpochs = new Map<string, number>();
	const hubReadOrders = new Map<string, number>();
	const hubAppliedOrders = new Map<string, number>();
	const inFlightReads = new Map<string, InFlightRead>();
	const inFlightEntries = new Set<string>();
	const inFlightUndos = new Set<string>();

	let disposed = false;
	let detailGeneration = 0;
	let latestHubs: readonly HubSessions[] = [];
	let latestErrors: Readonly<Record<string, string>> = {};
	let openState: OpenState | undefined;
	let pendingUndos: PendingPhoneQueueUndo[] = [];

	const notify = () => {
		if (!disposed) ports.changed();
	};

	const hubReachable = (hub: HubSessions): boolean =>
		hub.reachable && !latestErrors[hub.hubId];

	const hubEpoch = (hubId: string): number => hubEpochs.get(hubId) ?? 0;

	function bumpHubEpoch(hubId: string): number {
		const next = hubEpoch(hubId) + 1;
		hubEpochs.set(hubId, next);
		return next;
	}

	function entriesFor(
		hubs: readonly HubSessions[] = latestHubs,
		hubErrors: Readonly<Record<string, string>> = latestErrors,
	): PhoneQueuedEntry[] {
		const out: PhoneQueuedEntry[] = [];
		for (const hub of hubs) {
			const snap = snapshots.get(hub.hubId);
			if (!snap || snap.items.length === 0) continue;
			const reachable = hub.reachable && !hubErrors[hub.hubId];
			for (const item of snap.items) {
				out.push({
					key: phoneQueueKey(hub.hubId, item.queueId),
					hubId: hub.hubId,
					computer: hub.hubLabel,
					isServer: Boolean(hub.account),
					reachable,
					item,
				});
			}
		}
		return out;
	}

	function entryByKey(key: string): PhoneQueuedEntry | undefined {
		return entriesFor().find((entry) => entry.key === key);
	}

	function setHubItems(
		hubId: string,
		items: readonly PhoneQueuedStartSummary[],
		room: PhoneComputerRoom | null,
	): void {
		const previous = snapshots.get(hubId);
		const changed =
			!previous ||
			JSON.stringify(previous.items) !== JSON.stringify(items) ||
			JSON.stringify(previous.room) !== JSON.stringify(room);
		snapshots.set(hubId, { items, room });
		// If a fresh read proves an unconfirmed removal's item is still waiting,
		// the removal never happened on the computer so drop the stale recovery card.
		const itemIds = new Set(items.map((item) => item.queueId));
		const nextPending = pendingUndos.filter(
			(pending) =>
				!(
					pending.kind === "remove" &&
					pending.hubId === hubId &&
					pending.queueId !== undefined &&
					itemIds.has(pending.queueId)
				),
		);
		const pendingChanged = nextPending.length !== pendingUndos.length;
		if (pendingChanged) pendingUndos = nextPending;
		if (openState && !entryByKey(openState.key)) {
			openState = undefined;
		}
		if (changed || pendingChanged) notify();
	}

	async function refreshHub(
		hubId: string,
		force = false,
	): Promise<readonly PhoneQueuedStartSummary[] | null> {
		if (disposed) return null;
		const hub = latestHubs.find((each) => each.hubId === hubId);
		if (!hub || !hubReachable(hub) || !hubOffersQueue(hub)) return null;
		const epoch = hubEpoch(hubId);
		const running = inFlightReads.get(hubId);
		if (running && running.epoch === epoch && !force) {
			return running.promise;
		}
		const last = lastReadAt.get(hubId);
		if (!force && last !== undefined && now() - last < REFRESH_MIN_GAP_MS) {
			return snapshots.get(hubId)?.items ?? null;
		}
		const order = (hubReadOrders.get(hubId) ?? 0) + 1;
		hubReadOrders.set(hubId, order);

		const readPromise = (async (): Promise<readonly PhoneQueuedStartSummary[] | null> => {
			try {
				const answer = await ports.list(hubId, { schemaVersion: 1 });
				if (disposed) return null;
				// Ignore any read asked for before a write or overtaken by a newer answer.
				if (
					hubEpoch(hubId) !== epoch ||
					order < (hubAppliedOrders.get(hubId) ?? 0)
				) {
					return null;
				}
				hubAppliedOrders.set(hubId, order);
				lastReadAt.set(hubId, now());
				if ("error" in answer) {
					if (answer.error.code === "backend_expectation_mismatch") {
						if (snapshots.delete(hubId)) {
							if (openState && !entryByKey(openState.key)) openState = undefined;
							notify();
						}
					}
					return null;
				}
				const parsed = parsePhoneQueueList(answer.result);
				setHubItems(hubId, parsed.items, parsed.room);
				return parsed.items;
			} catch {
				// Keep the last snapshot across transient network failures.
				return null;
			} finally {
				if (inFlightReads.get(hubId)?.order === order) {
					inFlightReads.delete(hubId);
				}
			}
		})();

		inFlightReads.set(hubId, { epoch, order, promise: readPromise });
		return readPromise;
	}

	function observe(
		hubs: readonly HubSessions[],
		hubErrors: Readonly<Record<string, string>>,
		force = false,
	): void {
		latestHubs = hubs;
		latestErrors = hubErrors;
		const knownIds = new Set(hubs.map((hub) => hub.hubId));
		let pruned = false;
		for (const hubId of [...snapshots.keys()]) {
			const hub = hubs.find((each) => each.hubId === hubId);
			if (!knownIds.has(hubId) || (hub && hubReachable(hub) && !hubOffersQueue(hub))) {
				snapshots.delete(hubId);
				lastReadAt.delete(hubId);
				pruned = true;
			}
		}
		if (openState && !entryByKey(openState.key)) {
			openState = undefined;
			pruned = true;
		}
		if (pruned) notify();
		for (const hub of hubs) {
			if (hubReachable(hub) && hubOffersQueue(hub)) {
				void refreshHub(hub.hubId, force);
			}
		}
	}

	function openDetail(key: string): void {
		const entry = entryByKey(key);
		if (!entry) return;
		const mine = ++detailGeneration;
		openState = {
			key,
			loading: entry.reachable,
		};
		notify();
		if (!entry.reachable) return;
		void (async () => {
			try {
				const answer = await ports.get(entry.hubId, {
					schemaVersion: 1,
					queueId: entry.item.queueId,
				});
				if (disposed || mine !== detailGeneration || openState?.key !== key) return;
				if ("error" in answer) {
					if (answer.error.code === "agent_start_queue_not_found") {
						openState = undefined;
						notify();
						bumpHubEpoch(entry.hubId);
						void refreshHub(entry.hubId, true);
						return;
					}
					openState = {
						...openState,
						loading: false,
						detailError:
							answer.error.code === "agent_start_queue_starting"
								? t("work.queue.error.starting")
								: t("work.queue.detail.failed"),
					};
					notify();
					return;
				}
				const parsed = parsePhoneQueueDetail(answer.result);
				openState = {
					...openState,
					detail: parsed.item,
					loading: false,
					detailError: undefined,
				};
				notify();
			} catch {
				if (disposed || mine !== detailGeneration || openState?.key !== key) return;
				openState = {
					...openState,
					loading: false,
					detailError: t("work.queue.detail.failed"),
				};
				notify();
			}
		})();
	}

	function closeDetail(): void {
		if (!openState || openState.busy) return;
		detailGeneration += 1;
		openState = undefined;
		notify();
	}

	function setBusy(key: string, busy: QueueBusyAction | undefined): void {
		if (openState?.key !== key) return;
		openState = { ...openState, busy };
		notify();
	}

	function removeFromLocalSnapshot(hubId: string, queueId: string): void {
		const current = snapshots.get(hubId);
		if (!current) return;
		const remaining = current.items
			.filter((item) => item.queueId !== queueId)
			.map((item, index) => ({ ...item, position: index + 1 }));
		setHubItems(hubId, remaining, current.room);
	}

	function formatQueueErrorByCode(code: string, computer: string): string {
		if (code === "agent_start_queue_not_found") {
			return t("work.queue.error.notFound");
		}
		if (code === "agent_start_queue_starting") {
			return t("work.queue.error.starting");
		}
		return t("work.queue.error.actionFailed", { computer });
	}

	function formatStartNowFailure(
		error: { code: string; details?: unknown },
		entry: PhoneQueuedEntry,
	): string {
		if (error.code === "agent_start_queue_start_blocked") {
			const details = asRecord(error.details);
			const reason = parsePhoneQueueWaitReason(details?.waitReason);
			if (reason) {
				return formatPhoneQueueWaitReason(
					reason,
					entry.computer,
					now(),
					entry.item.providerId,
					currentLanguage(),
					entry.isServer,
				);
			}
		}
		return formatQueueErrorByCode(error.code, entry.computer);
	}

	async function startNow(entry: PhoneQueuedEntry): Promise<boolean> {
		if (disposed || inFlightEntries.has(entry.key)) return false;
		inFlightEntries.add(entry.key);
		bumpHubEpoch(entry.hubId);
		setBusy(entry.key, "startNow");
		try {
			const answer = await ports.startNow(entry.hubId, {
				schemaVersion: 1,
				queueId: entry.item.queueId,
			});
			if (disposed) return false;
			bumpHubEpoch(entry.hubId);
			if ("error" in answer) {
				setBusy(entry.key, undefined);
				void refreshHub(entry.hubId, true);
				ports.error(formatStartNowFailure(answer.error, entry));
				return false;
			}
			const parsed = parsePhoneQueueStartNow(answer.result);
			if (openState?.key === entry.key) openState = undefined;
			removeFromLocalSnapshot(entry.hubId, entry.item.queueId);
			void refreshHub(entry.hubId, true);
			void ports.refreshHubs();
			if (parsed.folderQuestion) {
				ports.report(t("work.queue.toast.folderWaits"));
				ports.showFolderQuestion(entry.hubId, parsed.folderQuestion);
			} else {
				ports.report(t("work.queue.toast.started", { title: entry.item.title }));
			}
			notify();
			return true;
		} catch {
			if (!disposed) {
				bumpHubEpoch(entry.hubId);
				setBusy(entry.key, undefined);
				void refreshHub(entry.hubId, true);
				ports.error(t("work.queue.error.unreachable", { computer: entry.computer }));
			}
			return false;
		} finally {
			inFlightEntries.delete(entry.key);
		}
	}

	async function reorder(
		entry: PhoneQueuedEntry,
		move: "up" | "first",
	): Promise<boolean> {
		if (disposed || inFlightEntries.has(entry.key)) return false;
		inFlightEntries.add(entry.key);
		bumpHubEpoch(entry.hubId);
		setBusy(entry.key, move);
		try {
			const answer = await ports.reorder(entry.hubId, {
				schemaVersion: 1,
				queueId: entry.item.queueId,
				move,
			});
			if (disposed) return false;
			bumpHubEpoch(entry.hubId);
			if ("error" in answer) {
				setBusy(entry.key, undefined);
				void refreshHub(entry.hubId, true);
				ports.error(formatQueueErrorByCode(answer.error.code, entry.computer));
				return false;
			}
			const parsed = parsePhoneQueueReorder(answer.result);
			const room = snapshots.get(entry.hubId)?.room ?? null;
			setHubItems(entry.hubId, parsed.items, room);
			if (openState?.key === entry.key) {
				const updated = parsed.items.find((item) => item.queueId === entry.item.queueId);
				openState = {
					...openState,
					busy: undefined,
					...(openState.detail && updated
						? { detail: { ...updated, note: openState.detail.note } }
						: {}),
				};
				notify();
			}
			void refreshHub(entry.hubId, true);
			return true;
		} catch {
			if (!disposed) {
				bumpHubEpoch(entry.hubId);
				setBusy(entry.key, undefined);
				void refreshHub(entry.hubId, true);
				ports.error(t("work.queue.error.unreachable", { computer: entry.computer }));
			}
			return false;
		} finally {
			inFlightEntries.delete(entry.key);
		}
	}

	function upsertPendingUndo(next: PendingPhoneQueueUndo): void {
		const index = pendingUndos.findIndex((item) => item.id === next.id);
		if (index < 0) pendingUndos = [...pendingUndos, next];
		else {
			const copy = [...pendingUndos];
			copy[index] = next;
			pendingUndos = copy;
		}
		notify();
	}

	function removePendingUndo(id: string): void {
		if (!pendingUndos.some((item) => item.id === id)) return;
		pendingUndos = pendingUndos.filter((item) => item.id !== id);
		notify();
	}

	function showRemovedToast(
		hubId: string,
		computer: string,
		title: string,
		undoToken: string | undefined,
	): void {
		if (undoToken) {
			const undoId = createId();
			let triggered = false;
			ports.report(
				{
					title: t("work.queue.toast.removed", { title }),
					action: {
						label: t("work.queue.undo"),
						run: () => {
							if (triggered) return;
							triggered = true;
							void attemptUndo({
								id: undoId,
								kind: "undo",
								hubId,
								computer,
								title,
								undoToken,
								error: "",
							});
						},
					},
				},
				QUEUE_UNDO_TOAST_MS,
			);
		} else {
			ports.report(t("work.queue.toast.removed", { title }));
		}
	}

	async function attemptUndo(pending: PendingPhoneQueueUndo): Promise<boolean> {
		if (disposed || inFlightUndos.has(pending.id)) return false;
		inFlightUndos.add(pending.id);
		bumpHubEpoch(pending.hubId);
		try {
			const answer = await ports.undo(pending.hubId, {
				schemaVersion: 1,
				idempotencyKey: pending.id,
				undoToken: pending.undoToken,
			});
			if (disposed) return false;
			bumpHubEpoch(pending.hubId);
			if ("error" in answer) {
				if (answer.error.code === "agent_start_queue_not_found") {
					// Read the current list first: if a previous Undo already worked
					// before a backend restart, the task is already back in line.
					const listed = await refreshHub(pending.hubId, true);
					if (disposed) return false;
					if (listed === null) {
						const message = t("work.queue.error.unreachable", {
							computer: pending.computer,
						});
						upsertPendingUndo({ ...pending, error: message });
						ports.error({
							title: message,
							action: {
								label: t("work.queue.retry"),
								run: () => void retryUndo(pending.id),
							},
						});
						return false;
					}
					removePendingUndo(pending.id);
					if (listed.some((item) => item.idempotencyKey === pending.id)) {
						ports.report(t("work.queue.toast.restored", { title: pending.title }));
						return true;
					}
					ports.error(
						t("work.queue.error.undoExpired", { computer: pending.computer }),
					);
					return false;
				}
				const message = formatQueueErrorByCode(
					answer.error.code,
					pending.computer,
				);
				upsertPendingUndo({ ...pending, error: message });
				ports.error({
					title: message,
					action: {
						label: t("work.queue.retry"),
						run: () => void retryUndo(pending.id),
					},
				});
				return false;
			}
			const parsed = parsePhoneQueueUndo(answer.result);
			removePendingUndo(pending.id);
			void refreshHub(pending.hubId, true);
			if (parsed.kind === "already_started") {
				void ports.refreshHubs();
				ports.report(t("work.queue.toast.started", { title: pending.title }));
			} else {
				ports.report(t("work.queue.toast.restored", { title: pending.title }));
			}
			return true;
		} catch {
			if (!disposed) {
				bumpHubEpoch(pending.hubId);
				const message = t("work.queue.error.unreachable", {
					computer: pending.computer,
				});
				upsertPendingUndo({ ...pending, error: message });
				ports.error({
					title: message,
					action: {
						label: t("work.queue.retry"),
						run: () => void retryUndo(pending.id),
					},
				});
			}
			return false;
		} finally {
			inFlightUndos.delete(pending.id);
		}
	}

	async function attemptRemoveRetry(
		pending: PendingPhoneQueueUndo,
	): Promise<boolean> {
		const queueId = pending.queueId;
		if (!queueId || disposed || inFlightUndos.has(pending.id)) return false;
		inFlightUndos.add(pending.id);
		bumpHubEpoch(pending.hubId);
		try {
			const answer = await ports.remove(pending.hubId, {
				schemaVersion: 1,
				queueId,
			});
			if (disposed) return false;
			bumpHubEpoch(pending.hubId);
			if ("error" in answer) {
				const code = answer.error.code;
				const terminal =
					code === "agent_start_queue_not_found" ||
					code === "agent_start_queue_starting" ||
					code === "phone_not_paired";
				const message = formatQueueErrorByCode(code, pending.computer);
				if (terminal) {
					removePendingUndo(pending.id);
					void refreshHub(pending.hubId, true);
					ports.error(message);
				} else {
					upsertPendingUndo({ ...pending, error: message });
					void refreshHub(pending.hubId, true);
					ports.error({
						title: message,
						action: {
							label: t("work.queue.retry"),
							run: () => void retryUndo(pending.id),
						},
					});
				}
				return false;
			}
			const parsed = parsePhoneQueueRemove(answer.result);
			removePendingUndo(pending.id);
			if (openState?.key === pending.id) openState = undefined;
			removeFromLocalSnapshot(pending.hubId, queueId);
			void refreshHub(pending.hubId, true);
			showRemovedToast(
				pending.hubId,
				pending.computer,
				pending.title,
				parsed.undoToken,
			);
			notify();
			return true;
		} catch {
			if (!disposed) {
				bumpHubEpoch(pending.hubId);
				const message = t("work.queue.error.unreachable", {
					computer: pending.computer,
				});
				upsertPendingUndo({ ...pending, error: message });
				void refreshHub(pending.hubId, true);
				ports.error({
					title: message,
					action: {
						label: t("work.queue.retry"),
						run: () => void retryUndo(pending.id),
					},
				});
			}
			return false;
		} finally {
			inFlightUndos.delete(pending.id);
		}
	}

	async function retryUndo(id: string): Promise<boolean> {
		const pending = pendingUndos.find((item) => item.id === id);
		if (pending) {
			return pending.kind === "remove"
				? attemptRemoveRetry(pending)
				: attemptUndo(pending);
		}
		const liveEntry = entryByKey(id);
		if (liveEntry) return remove(liveEntry);
		return false;
	}

	function discardUndo(id: string): void {
		if (inFlightUndos.has(id)) return;
		removePendingUndo(id);
	}

	async function remove(entry: PhoneQueuedEntry): Promise<boolean> {
		if (disposed || inFlightEntries.has(entry.key)) return false;
		inFlightEntries.add(entry.key);
		bumpHubEpoch(entry.hubId);
		setBusy(entry.key, "remove");
		const holdPendingRemove = (message: string): void => {
			upsertPendingUndo({
				id: entry.key,
				kind: "remove",
				hubId: entry.hubId,
				computer: entry.computer,
				title: entry.item.title,
				queueId: entry.item.queueId,
				undoToken: "",
				error: message,
			});
			ports.error({
				title: message,
				action: {
					label: t("work.queue.retry"),
					run: () => void retryUndo(entry.key),
				},
			});
		};
		try {
			const answer = await ports.remove(entry.hubId, {
				schemaVersion: 1,
				queueId: entry.item.queueId,
			});
			if (disposed) return false;
			bumpHubEpoch(entry.hubId);
			if ("error" in answer) {
				setBusy(entry.key, undefined);
				const code = answer.error.code;
				const message = formatQueueErrorByCode(code, entry.computer);
				const terminal =
					code === "agent_start_queue_not_found" ||
					code === "agent_start_queue_starting" ||
					code === "phone_not_paired";
				if (terminal) {
					ports.error(message);
				} else {
					holdPendingRemove(message);
				}
				void refreshHub(entry.hubId, true);
				return false;
			}
			const parsed = parsePhoneQueueRemove(answer.result);
			removePendingUndo(entry.key);
			if (openState?.key === entry.key) openState = undefined;
			removeFromLocalSnapshot(entry.hubId, entry.item.queueId);
			void refreshHub(entry.hubId, true);
			showRemovedToast(
				entry.hubId,
				entry.computer,
				entry.item.title,
				parsed.undoToken,
			);
			notify();
			return true;
		} catch {
			if (!disposed) {
				bumpHubEpoch(entry.hubId);
				setBusy(entry.key, undefined);
				holdPendingRemove(
					t("work.queue.error.unreachable", { computer: entry.computer }),
				);
				void refreshHub(entry.hubId, true);
			}
			return false;
		} finally {
			inFlightEntries.delete(entry.key);
		}
	}

	function openDetailModel(): OpenPhoneQueueDetail | undefined {
		if (!openState) return undefined;
		const entry = entryByKey(openState.key);
		if (!entry) return undefined;
		const detail = openState.detail
			? openState.detail.updatedAtMs > entry.item.updatedAtMs
				? openState.detail
				: { ...entry.item, note: openState.detail.note }
			: undefined;
		return {
			entry,
			detail,
			loading: openState.loading,
			detailError: openState.detailError,
			busy: openState.busy,
		};
	}

	function dispose(): void {
		disposed = true;
	}

	return {
		observe,
		entries: entriesFor,
		pendingUndos: (): readonly PendingPhoneQueueUndo[] => pendingUndos,
		openDetail,
		closeDetail,
		openDetailModel,
		startNow,
		reorder,
		remove,
		retryUndo,
		discardUndo,
		dispose,
	};
}
