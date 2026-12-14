import {
	type NotificationDispatchReceipt,
	type NotificationTarget,
	notificationBackendFailure,
	notificationDispatch,
	notificationWithdraw,
} from "@/lib/ipc/notifications";
import { notificationSoundForDispatch } from "@/lib/settings/notifyPrefs";
import { DEFAULT_NOTIFY_PREFS, type NotifyPrefs, useStore } from "@/store";

/** 현재 알림 설정 (구버전 저장분은 기본값과 병합). */
export function notifyPrefs(): NotifyPrefs {
	return { ...DEFAULT_NOTIFY_PREFS, ...useStore.getState().notifyPrefs };
}

/** Dure 신원으로 시스템 알림을 요청하고 OS adapter receipt를 돌려준다. */
export function systemNotify(
	title: string,
	body: string,
	options?: { eventId?: string; target?: NotificationTarget },
): Promise<NotificationDispatchReceipt> {
	const sound = notificationSoundForDispatch(notifyPrefs().sound);
	return notificationDispatch(
		title,
		body,
		sound,
		options?.eventId,
		options?.target,
	).catch(notificationBackendFailure);
}

/** Takes notifications this app delivered back off the system's list, by
 * their event ids. Where it cannot, or the native side fails, nothing
 * changes. */
export function systemWithdraw(eventIds: readonly string[]): Promise<void> {
	if (eventIds.length === 0) return Promise.resolve();
	return notificationWithdraw(eventIds).then(
		() => {},
		() => {},
	);
}
