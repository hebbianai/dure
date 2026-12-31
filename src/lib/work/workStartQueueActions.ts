import { t } from "@/lib/i18n";
import {
	listQueuedAgentStarts,
	parseQueuedStartWaitReason,
	removeQueuedAgentStart,
	reorderQueuedAgentStart,
	startQueuedAgentNow,
	enqueueAgentStart,
	type QueuedStartDetail,
} from "@/lib/ipc/dureAgentStartQueue";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { waitsForFolderTrust } from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { showErrorToast, showToast } from "@/lib/toast";
import { useStore } from "@/store";
import {
	formatQueueWaitReason,
	patchQueuedStartRestore,
	queuedEntryServerName,
	queueItemKey,
	type QueuedStartFieldPatch,
	type QueuedWorkEntry,
} from "./workStartQueue";
import { refreshWorkStartQueue } from "./workStartQueueRuntime";
import {
	type PendingQueueRestore,
	useWorkStartQueueStore,
} from "./workStartQueueStore";
import { useWorkConversationStore } from "./workConversationStore";
import { useWorkNewStore } from "./workNewStore";

const UNDO_TOAST_MS = 8_000;
const inFlightRestoreIds = new Set<string>();

/** Selects a queued item in Work, closing Work New so its detail pane shows. */
export function selectQueuedWorkItem(key: string): void {
	useWorkNewStore.getState().close();
	useWorkConversationStore.getState().leaveAppRequests();
	useWorkStartQueueStore.getState().select(key);
}

function routeAuthorityFor(profileId: string) {
	return useWorkStartQueueStore.getState().byProfile[profileId]?.routeAuthority;
}

function formatStartNowError(
	error: unknown,
	entry: QueuedWorkEntry,
): string {
	if (
		error instanceof DureBackendRequestError &&
		error.code === "agent_start_queue_start_blocked"
	) {
		const reason = parseQueuedStartWaitReason(error.details?.waitReason);
		if (reason) {
			const route = routeAuthorityFor(entry.profileId);
			const serverName = queuedEntryServerName(
				entry.profileId,
				route,
				useStore.getState().sshHosts,
			);
			return formatQueueWaitReason(reason, Date.now(), undefined, {
				serverName,
				providerId: entry.item.providerId,
			});
		}
	}
	return error instanceof Error ? error.message : String(error);
}

/** Starts a queued item right away and refreshes the band. */
export async function startQueuedWorkItemNow(
	entry: QueuedWorkEntry,
): Promise<boolean> {
	try {
		const result = await startQueuedAgentNow(
			entry.profileId,
			entry.item.queueId,
			routeAuthorityFor(entry.profileId),
		);
		const store = useWorkStartQueueStore.getState();
		if (store.selectedKey === entry.key) store.clearSelection();
		refreshWorkStartQueue(entry.profileId);
		const receipt = asRecord(asRecord(result.started)?.receipt);
		if (waitsForFolderTrust(receipt)) {
			showToast(t("work.new.folderWaits"));
		} else {
			showToast(t("work.queue.toast.started", { title: entry.item.title }));
		}
		return true;
	} catch (error) {
		refreshWorkStartQueue(entry.profileId);
		showErrorToast(formatStartNowError(error, entry));
		return false;
	}
}

/** Moves a queued item up one slot or to the front of the line. */
export async function reorderQueuedWorkItem(
	entry: QueuedWorkEntry,
	direction: "up" | "first",
): Promise<boolean> {
	try {
		await reorderQueuedAgentStart(
			entry.profileId,
			entry.item.queueId,
			direction,
			routeAuthorityFor(entry.profileId),
		);
		refreshWorkStartQueue(entry.profileId);
		return true;
	} catch (error) {
		refreshWorkStartQueue(entry.profileId);
		showErrorToast(error instanceof Error ? error.message : String(error));
		return false;
	}
}

async function restoreQueuePosition(
	profileId: string,
	queueId: string,
	targetPosition: number,
	currentPosition: number,
	routeAuthority: ReturnType<typeof routeAuthorityFor>,
): Promise<void> {
	if (targetPosition <= 0 || currentPosition <= targetPosition) return;
	if (targetPosition === 1) {
		await reorderQueuedAgentStart(
			profileId,
			queueId,
			"first",
			routeAuthority,
		).catch(() => {});
		return;
	}
	const steps = Math.min(currentPosition - targetPosition, 128);
	let position = currentPosition;
	for (let step = 0; step < steps && position > targetPosition; step += 1) {
		const moved = await reorderQueuedAgentStart(
			profileId,
			queueId,
			"up",
			routeAuthority,
		).catch(() => undefined);
		if (!moved || moved.position >= position) break;
		position = moved.position;
	}
}

function successToastKey(patch: QueuedStartFieldPatch): string {
	switch (patch.kind) {
		case "undo":
			return "work.queue.toast.restored";
		case "account":
			return "work.queue.toast.accountChanged";
		case "model":
			return "work.queue.toast.modelChanged";
		case "permission":
			return "work.queue.toast.permissionChanged";
	}
}

async function attemptPendingRestore(
	pending: PendingQueueRestore,
	explicitRouteAuthority?: DureBackendRouteAuthorityV1,
): Promise<{ readonly ok: boolean; readonly queueId: string | null }> {
	if (inFlightRestoreIds.has(pending.id)) {
		return { ok: false, queueId: null };
	}
	inFlightRestoreIds.add(pending.id);
	try {
		const request = patchQueuedStartRestore(
			pending.restore,
			pending.patch,
			pending.id,
		);
		const outcome = await enqueueAgentStart(
			pending.profileId,
			request,
			explicitRouteAuthority ?? routeAuthorityFor(pending.profileId),
		);
		useWorkStartQueueStore.getState().removePendingRestore(pending.id);
		if (outcome.kind === "queued") {
			await restoreQueuePosition(
				pending.profileId,
				outcome.item.queueId,
				pending.previousPosition,
				outcome.item.position,
				outcome.routeAuthority,
			);
			if (pending.patch.kind === "undo") {
				refreshWorkStartQueue(pending.profileId);
			} else {
				await syncProfileSnapshot(pending.profileId);
				const nextKey = queueItemKey(pending.profileId, outcome.item.queueId);
				useWorkConversationStore.getState().leaveAppRequests();
				useWorkStartQueueStore.getState().select(nextKey);
			}
			showToast(
				t(successToastKey(pending.patch), { title: pending.title }),
			);
			return { ok: true, queueId: outcome.item.queueId };
		}
		refreshWorkStartQueue(pending.profileId);
		useWorkStartQueueStore.getState().clearSelection();
		showToast(t("work.queue.toast.started", { title: pending.title }));
		return { ok: true, queueId: null };
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		useWorkStartQueueStore.getState().upsertPendingRestore({
			...pending,
			error: message,
		});
		showErrorToast(message, {
			action: {
				label: t("common.retry"),
				run: () => void retryPendingQueueRestore(pending.id),
			},
		});
		return { ok: false, queueId: null };
	} finally {
		inFlightRestoreIds.delete(pending.id);
	}
}

/** Retries a failed Undo or single-field replacement using the exact same
 * `idempotencyKey` (`id`) and saved task payload until confirmed. */
export async function retryPendingQueueRestore(id: string): Promise<boolean> {
	const pending = useWorkStartQueueStore
		.getState()
		.pendingRestores.find((item) => item.id === id);
	if (!pending) return false;
	const result = await attemptPendingRestore(pending);
	return result.ok;
}

/** Discards an unconfirmed Undo or single-field replacement when the user
 * explicitly chooses not to retry it. */
export function discardPendingQueueRestore(id: string): void {
	useWorkStartQueueStore.getState().removePendingRestore(id);
}

/** Removes a queued item and offers Undo in the confirmation toast when the
 * backend returned a restore payload (#4858 design review point #7). Keeps a
 * stable idempotency key and preserves the task text on failure so retries
 * never lose text or queue duplicates. */
export async function removeQueuedWorkItemWithUndo(
	entry: QueuedWorkEntry,
): Promise<boolean> {
	try {
		const removed = await removeQueuedAgentStart(
			entry.profileId,
			entry.item.queueId,
			routeAuthorityFor(entry.profileId),
		);
		const store = useWorkStartQueueStore.getState();
		if (store.selectedKey === entry.key) store.clearSelection();
		refreshWorkStartQueue(entry.profileId);
		const restore = removed.restore;
		if (restore) {
			const undoId = crypto.randomUUID();
			let started = false;
			showToast(t("work.queue.toast.removed", { title: entry.item.title }), {
				ms: UNDO_TOAST_MS,
				action: {
					label: t("work.queue.undo"),
					run: () => {
						if (started) return;
						started = true;
						void attemptPendingRestore(
							{
								id: undoId,
								profileId: entry.profileId,
								title: entry.item.title,
								previousPosition: entry.item.position,
								restore,
								patch: { kind: "undo" },
								error: "",
							},
							removed.routeAuthority,
						);
					},
				},
			});
		} else {
			showToast(t("work.queue.toast.removed", { title: entry.item.title }));
		}
		return true;
	} catch (error) {
		refreshWorkStartQueue(entry.profileId);
		showErrorToast(error instanceof Error ? error.message : String(error));
		return false;
	}
}

async function syncProfileSnapshot(profileId: string): Promise<void> {
	try {
		const latest = await listQueuedAgentStarts(profileId);
		if (latest) {
			useWorkStartQueueStore.getState().setProfileSnapshot(profileId, {
				supported: true,
				items: latest.items,
				room: latest.room,
				routeAuthority: latest.routeAuthority,
			});
			return;
		}
	} catch {
		// Fall back to background refresh below.
	}
	refreshWorkStartQueue(profileId);
}

/** Replaces a single unavailable field (account, model, or permission) on a
 * queued start while keeping the rest of the saved task intact (#4858).
 * Removes the old entry FIRST so ownership is settled and the task can never
 * run twice; if re-enqueue fails, the task text and stable idempotency key stay
 * preserved in `pendingRestores` with Try again until confirmed. */
export async function replaceQueuedWorkItemField(
	profileId: string,
	detail: QueuedStartDetail,
	patch: Exclude<QueuedStartFieldPatch, { kind: "undo" }>,
): Promise<string | null> {
	if (!detail.restore) {
		showErrorToast(t("work.queue.recoveryUnavailable"));
		return null;
	}
	let removed: Awaited<ReturnType<typeof removeQueuedAgentStart>>;
	try {
		removed = await removeQueuedAgentStart(
			profileId,
			detail.queueId,
			routeAuthorityFor(profileId),
		);
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		if (
			error instanceof DureBackendRequestError &&
			(error.code === "agent_start_queue_not_found" ||
				error.code === "agent_start_queue_starting")
		) {
			refreshWorkStartQueue(profileId);
			showErrorToast(message);
			return null;
		}
		// Removal answer may have been lost after the backend already removed the
		// entry. Re-read the queue before deciding whether anything changed.
		const latest = await listQueuedAgentStarts(profileId).catch(() => undefined);
		if (latest) {
			useWorkStartQueueStore.getState().setProfileSnapshot(profileId, {
				supported: true,
				items: latest.items,
				room: latest.room,
				routeAuthority: latest.routeAuthority,
			});
			if (latest.items.some((item) => item.queueId === detail.queueId)) {
				showErrorToast(message);
				return null;
			}
		} else {
			refreshWorkStartQueue(profileId);
		}
		// Entry is gone or unreadable: keep the task without enqueueing by itself,
		// and tell the person it may already have started.
		const replaceId = crypto.randomUUID();
		const uncertain = t("work.queue.removeAnswerLost");
		useWorkStartQueueStore.getState().upsertPendingRestore({
			id: replaceId,
			profileId,
			title: detail.title,
			previousPosition: detail.position,
			restore: detail.restore,
			patch,
			error: uncertain,
		});
		showErrorToast(uncertain, {
			action: {
				label: t("common.retry"),
				run: () => void retryPendingQueueRestore(replaceId),
			},
		});
		return null;
	}
	const restore = removed.restore ?? detail.restore;
	const replaceId = crypto.randomUUID();
	const result = await attemptPendingRestore(
		{
			id: replaceId,
			profileId,
			title: detail.title,
			previousPosition: detail.position,
			restore,
			patch,
			error: "",
		},
		removed.routeAuthority,
	);
	return result.queueId;
}
