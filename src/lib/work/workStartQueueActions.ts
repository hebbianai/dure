import { t } from "@/lib/i18n";
import {
	enqueueAgentStart,
	listQueuedAgentStarts,
	parseQueuedStartWaitReason,
	removeQueuedAgentStart,
	reorderQueuedAgentStart,
	startQueuedAgentNow,
	type QueuedStartDetail,
	type QueuedStartRestore,
} from "@/lib/ipc/dureAgentStartQueue";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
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
import { useWorkStartQueueStore } from "./workStartQueueStore";
import { useWorkNewStore } from "./workNewStore";

const UNDO_TOAST_MS = 8_000;

/** Selects a queued item in Work, closing Work New so its detail pane shows. */
export function selectQueuedWorkItem(key: string): void {
	useWorkNewStore.getState().close();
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

async function restoreRemovedQueuedWorkItem(
	profileId: string,
	restore: QueuedStartRestore,
	previousPosition: number,
	title: string,
): Promise<void> {
	try {
		const freshKey = crypto.randomUUID();
		const request = patchQueuedStartRestore(
			restore,
			{ kind: "undo" },
			freshKey,
		);
		const outcome = await enqueueAgentStart(
			profileId,
			request,
			routeAuthorityFor(profileId),
		);
		if (outcome.kind === "queued") {
			await restoreQueuePosition(
				profileId,
				outcome.item.queueId,
				previousPosition,
				outcome.item.position,
				outcome.routeAuthority,
			);
		}
		refreshWorkStartQueue(profileId);
		showToast(t("work.queue.toast.restored", { title }));
	} catch (error) {
		showErrorToast(error instanceof Error ? error.message : String(error));
	}
}

/** Removes a queued item and offers Undo in the confirmation toast when the
 * backend returned a restore payload (#4858 design review point #7). */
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
			let undone = false;
			showToast(t("work.queue.toast.removed", { title: entry.item.title }), {
				ms: UNDO_TOAST_MS,
				action: {
					label: t("work.queue.undo"),
					run: () => {
						if (undone) return;
						undone = true;
						void restoreRemovedQueuedWorkItem(
							entry.profileId,
							restore,
							entry.item.position,
							entry.item.title,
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
 * queued start while keeping the rest of the saved task intact (#4858 design
 * review point #3). Enqueues the replacement FIRST so the task is never lost if
 * enqueueing fails, then removes the old row. */
export async function replaceQueuedWorkItemField(
	profileId: string,
	detail: QueuedStartDetail,
	patch: Exclude<QueuedStartFieldPatch, { kind: "undo" }>,
): Promise<string | null> {
	if (!detail.restore) {
		showErrorToast(t("work.queue.recoveryUnavailable"));
		return null;
	}
	try {
		const freshKey = crypto.randomUUID();
		const request = patchQueuedStartRestore(detail.restore, patch, freshKey);
		const outcome = await enqueueAgentStart(
			profileId,
			request,
			routeAuthorityFor(profileId),
		);
		await removeQueuedAgentStart(
			profileId,
			detail.queueId,
			outcome.routeAuthority,
		).catch((error: unknown) => {
			if (
				error instanceof DureBackendRequestError &&
				error.code === "agent_start_queue_not_found"
			) {
				return;
			}
			throw error;
		});
		if (outcome.kind === "queued") {
			// Removing the old entry shifted the replacement down by 1 if it sat behind it.
			const currentAfterRemove = Math.max(1, outcome.item.position - 1);
			await restoreQueuePosition(
				profileId,
				outcome.item.queueId,
				detail.position,
				currentAfterRemove,
				outcome.routeAuthority,
			);
			await syncProfileSnapshot(profileId);
			const nextKey = queueItemKey(profileId, outcome.item.queueId);
			useWorkStartQueueStore.getState().select(nextKey);
			const toastKey =
				patch.kind === "account"
					? "work.queue.toast.accountChanged"
					: patch.kind === "model"
						? "work.queue.toast.modelChanged"
						: "work.queue.toast.permissionChanged";
			showToast(t(toastKey, { title: detail.title }));
			return outcome.item.queueId;
		}
		refreshWorkStartQueue(profileId);
		useWorkStartQueueStore.getState().clearSelection();
		showToast(t("work.queue.toast.started", { title: detail.title }));
		return null;
	} catch (error) {
		refreshWorkStartQueue(profileId);
		showErrorToast(error instanceof Error ? error.message : String(error));
		return null;
	}
}
