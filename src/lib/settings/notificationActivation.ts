import { getCurrentWindow } from "@tauri-apps/api/window";
import {
	NOTIFICATION_ACTIVATION_AVAILABLE_EVENT,
	type NotificationActivation,
	type NotificationConversationTarget,
	type NotificationPaneTarget,
	type NotificationTarget,
	notificationActivationTake,
} from "@/lib/ipc/notifications";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { resolveNotificationPaneTarget } from "@/lib/settings/notificationPaneTarget";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { useStore } from "@/store";

type CurrentWindow = ReturnType<typeof getCurrentWindow>;

async function bringForward(window: CurrentWindow): Promise<void> {
	await window.show().catch(() => {});
	await window.unminimize().catch(() => {});
	await window.setFocus().catch(() => {});
}

/** 현재 pane 소유권을 다시 검증한 뒤 메인 창과 정확한 pane을 앞으로 가져온다. */
async function openPane(
	target: NotificationPaneTarget,
	window: CurrentWindow,
): Promise<boolean> {
	if (target.windowLabel && target.windowLabel !== window.label) return false;
	const state = useStore.getState();
	const resolved = resolveNotificationPaneTarget(
		target.panelId,
		target.desktopId,
		state.layouts,
		mountedDockviewEntries(),
	);
	if (!resolved) return false;
	await bringForward(window);
	navigateToPanel(resolved.desktopId, resolved.panelId);
	return true;
}

/** A team message: this window shows its conversation. */
async function openConversation(
	target: NotificationConversationTarget,
	window: CurrentWindow,
): Promise<boolean> {
	await bringForward(window);
	openTeamConversation(target);
	return true;
}

type Opener<T> = (target: T, window: CurrentWindow) => Promise<boolean>;

/** What opens each kind of target. */
const OPENERS: {
	[K in NotificationTarget["kind"]]: Opener<
		Extract<NotificationTarget, { kind: K }>
	>;
} = { pane: openPane, conversation: openConversation };

/** Opens what a clicked notification names, in this window. */
export async function focusNotificationActivation(
	activation: NotificationActivation,
): Promise<boolean> {
	const { target } = activation;
	const open = OPENERS[target.kind] as Opener<typeof target>;
	return open(target, getCurrentWindow());
}

/**
 * 네이티브 delegate의 bounded queue를 소비한다. listener를 먼저 설치한 뒤 queue를
 * drain하므로, 종료 상태에서 알림을 눌러 앱이 부팅되는 경우에도 신호가 유실되지
 * 않는다. event payload는 wake-up일 뿐이고 실제 route의 권위는 take IPC다.
 */
export function installNotificationActivationHandler(): () => void {
	let disposed = false;
	let unlisten: (() => void) | undefined;
	let draining = false;
	let drainAgain = false;

	const drain = async () => {
		if (draining) {
			drainAgain = true;
			return;
		}
		draining = true;
		try {
			do {
				drainAgain = false;
				while (!disposed) {
					const activation = await notificationActivationTake();
					if (!activation) break;
					await focusNotificationActivation(activation);
				}
			} while (!disposed && drainAgain);
		} catch (error) {
			console.warn(
				"[notification] failed to open notification click target",
				error,
			);
		} finally {
			draining = false;
		}
	};

	void listenWhenReady(NOTIFICATION_ACTIVATION_AVAILABLE_EVENT, () => {
		void drain();
	})
		.then((dispose) => {
			if (disposed) dispose();
			else {
				unlisten = dispose;
				void drain();
			}
		})
		.catch((error) => {
			console.warn(
				"[notification] failed to install notification click listener",
				error,
			);
		});

	return () => {
		disposed = true;
		unlisten?.();
	};
}
