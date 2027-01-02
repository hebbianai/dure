import { getCurrentWindow } from "@tauri-apps/api/window";
import { openWaitingAgent } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	NOTIFICATION_ACTIVATION_AVAILABLE_EVENT,
	type NotificationActivation,
	type NotificationConversationTarget,
	type NotificationPaneTarget,
	type NotificationTarget,
	type NotificationWorkTarget,
	notificationActivationTake,
} from "@/lib/ipc/notifications";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { resolveNotificationPaneTarget } from "@/lib/settings/notificationPaneTarget";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useStore } from "@/store";

type CurrentWindow = ReturnType<typeof getCurrentWindow>;

/** The agent whose request the alert tells, where that is answered now: its
 * card or its own terminal in Work. False for one this window doesn't list. */
async function openAsking(agentId: string | undefined, window: CurrentWindow): Promise<boolean> {
	if (agentId === undefined || !openWaitingAgent(agentId)) return false;
	await bringWindowForward(window);
	return true;
}

/** The pane's window brings forward the agent that asks (#4173), or its Work
 * conversation that the alert's message is kept in (#3105); otherwise the
 * pane, once its current owner is checked again. */
async function openPane(
	target: NotificationPaneTarget,
	window: CurrentWindow,
): Promise<boolean> {
	if (target.windowLabel && target.windowLabel !== window.label) return false;
	if (await openAsking(target.agent, window)) return true;
	if (target.work) {
		await openWorkConversation(target.work);
		return true;
	}
	const state = useStore.getState();
	const resolved = resolveNotificationPaneTarget(
		target.panelId,
		target.desktopId,
		state.layouts,
		mountedDockviewEntries(),
	);
	if (!resolved) return false;
	await bringWindowForward(window);
	navigateToPanel(resolved.desktopId, resolved.panelId);
	return true;
}

/** Follow the same pending channel as the Work row. Without a current
 * pair or a live local conversation, keep the original Channels target. */
async function openConversation(
	target: NotificationConversationTarget,
	window: CurrentWindow,
): Promise<boolean> {
	const key = conversationKey(target.organization, target.conversation);
	const agentId = useTeamUnread.getState().teammateQuestions?.get(key);
	if (agentId && directConversations().getState().rows.some((row) =>
		row.source.profile === LOCAL_BACKEND_PROFILE && liveDirectAgentId(row) === agentId)) {
		await openWorkRow({ key: agentKey(LOCAL_BACKEND_PROFILE, agentId) });
		return true;
	}
	await bringWindowForward(window);
	openTeamConversation(target);
	return true;
}

/** An agent without a pane: where it is answered, or its conversation. A group
 * opens Work without picking one of its agents. */
async function openWork(target: NotificationWorkTarget, window: CurrentWindow): Promise<boolean> {
	if (target.conversation === undefined) {
		if (await openAsking(target.agent, window)) return true;
		await bringWindowForward(window);
		useWindowSidebarStore.getState().showTab("work");
	} else {
		await openWorkConversation(target);
	}
	return true;
}

type Opener<T> = (target: T, window: CurrentWindow) => Promise<boolean>;

/** What opens each kind of target. */
const OPENERS: {
	[K in NotificationTarget["kind"]]: Opener<
		Extract<NotificationTarget, { kind: K }>
	>;
} = { pane: openPane, conversation: openConversation, work: openWork };

/**
 * What a click on an agent's alert opens, the one rule for every agent
 * alert (#3105): the conversation in Work its message is kept in (`work`),
 * the agent whose request it tells (`asking`), opened where that is answered
 * at the click (#3113, #4173), or else the agent's pane. Either rides beside
 * the pane, so a build before it reads the pane alone and opens it; an agent
 * with no pane is named without one.
 */
export function agentAlertTarget({
	pane,
	work: place,
	asking,
	windowLabel,
}: {
	pane?: Pick<NotificationPaneTarget, "desktopId" | "panelId">;
	work?: "list" | { organization: string; conversation: string };
	/** The agent, by its id, when the alert tells its request. */
	asking?: string;
	/** The window that sends the alert. */
	windowLabel: string;
}): NotificationTarget | undefined {
	if (place === "list") return { kind: "work", windowLabel };
	const work = place
		? { organization: place.organization, conversation: place.conversation }
		: undefined;
	if (pane) {
		return {
			kind: "pane",
			desktopId: pane.desktopId,
			panelId: pane.panelId,
			windowLabel,
			...(work ? { work } : {}),
			...(asking ? { agent: asking } : {}),
		};
	}
	if (work) return { kind: "work", ...work, windowLabel };
	return asking ? { kind: "work", agent: asking, windowLabel } : undefined;
}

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
