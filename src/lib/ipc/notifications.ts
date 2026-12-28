// ipc/notifications — Dure 네이티브 알림 권한·전송 receipt.
// invoke 래퍼는 architecture fitness 규칙에 따라 ipc 경계만 소유한다.

import { invoke } from "@tauri-apps/api/core";
import type { LimitNotice } from "@/lib/ipc/dureAgentNotices";

/** The Host an agent runs on through its own backend (`host_hub.rs`). */
export interface AlertingHost {
	/** The SSH Host, as the phones' catalog names its box. */
	readonly boxId: string;
	/** The backend profile that reaches it. */
	readonly profileId: string;
}

export const pushAgentNotification = (
	event: {
		kind: "approval" | "failure" | "input";
		eventId: string;
		/** The phone's key for the agent, so a tap on the alert opens it. */
		sessionId?: string;
		/** The pending terminal approval. */
		approval?: { attentionId: string; terminalEpoch: string };
		/** A Chat permission in its interaction, instead of a terminal approval. */
		chatApproval?: { interactionSessionId: string; requestId: string };
	},
	/** Not sent on: the desktop offers a reply only where it serves prompts. */
	provider?: string,
	/** The Host whose own phone hub may have told a phone already: such a phone
	 * is left out (#2247). */
	onHost?: AlertingHost,
) =>
	invoke<void>("hub_push_agent_notification", {
		event,
		provider: provider ?? null,
		onHost: onHost ?? null,
	});

/** What became of one backend's notice on the desktop, under the subscriber
 * the notice feed named (`hub_notice_receipt`). */
export interface AgentNoticeReceipt {
	readonly notice: string;
	readonly subscriber: string;
	readonly status: string;
	readonly reason?: string;
}

/** Tells the backend of `profileId`, whose feed told this window of the
 * notice, what the desktop did with it. */
export const agentNoticeReceipt = (
	profileId: string,
	receipt: AgentNoticeReceipt,
) =>
	invoke<void>("hub_notice_receipt", {
		profileId,
		receipt: { ...receipt, reason: receipt.reason ?? null },
	});

/** A server's notice, for this computer's phones (`hub_relay_notice`).
 * `server` is the person's name for that server. */
export interface RelayedAgentNotice {
	readonly server: string;
	/** The server's id of the notice. */
	readonly notice: string;
	readonly limitCount?: number;
	/** What a limit notice's text says, for the phones' own words. */
	readonly limit?: LimitNotice;
	/** The key the phone lists the sender under, when it is an agent. */
	readonly key?: string;
	readonly text: string;
	/** The Host whose own phone hub may have told a phone already: such a phone
	 * is left out (#2247). */
	readonly onHost?: AlertingHost;
}

/** The person's name for a server as the hub takes it: its first line,
 * without controls or characters nobody sees, cut to 64 code points. Null
 * when nothing is left. The desktop and the relay show the same name. */
export const shownServerName = (name: string) =>
	invoke<string | null>("hub_shown_server_name", { name });

/** Hands a server's notice to this computer's backend, whose hub serves the
 * phones. It checks the notice again and tells no app of it. Resolves to how
 * many milliseconds to wait before trying again when the backend
 * rate-limited it, else null. */
export const relayAgentNotice = (notice: RelayedAgentNotice) =>
	invoke<number | null>("hub_relay_notice", {
		notice: {
			...notice,
			key: notice.key ?? null,
			onHost: notice.onHost ?? null,
		},
	});

/** Why the app refused a notice's text. The Rust admission owns the rules. */
export type AgentNoticeTextRefusal =
	| "empty"
	| "too_long"
	| "control_character"
	| "format_character";

export type AgentNoticeAdmission =
	| { outcome: "admitted"; notice: string }
	| { outcome: "rate_limited"; retryAfterMs: number }
	| { outcome: "invalid"; reason: AgentNoticeTextRefusal };

/** Asks the app's one notice admission to let `sender` show `text`: it checks
 * the text and spends the sender's rate-limit budget. */
export const agentNoticeAdmit = (sender: string, text: string) =>
	invoke<AgentNoticeAdmission>("agent_notice_admit", { sender, text });

export type NotificationAuthorization =
	| "authorized"
	| "denied"
	| "not-determined"
	| "unknown";

export type NotificationSender =
	| "dure-app"
	| "dure-installed-bridge"
	| "unknown";

export type NotificationPresentation =
	| "temporary"
	| "persistent"
	| "disabled"
	| "unknown";

export interface NativeNotificationStatus {
	authorization: NotificationAuthorization;
	sender: NotificationSender;
	bundleIdentifier: string;
	presentation: NotificationPresentation;
	detail?: string | null;
}

export interface NotificationDispatchReceipt extends NativeNotificationStatus {
	accepted: boolean;
	reason?:
		| "permission-denied"
		| "permission-not-requested"
		| "duplicate-event"
		| "dispatch-failed"
		| "backend-error"
		| null;
}

export interface NotificationPaneTarget {
	windowLabel?: string;
	desktopId: string;
	panelId: string;
	/** The Work conversation the alert's message is kept in, which this
	 * build opens instead of the pane. A build before it reads the pane alone
	 * and opens it (#3105). */
	work?: NotificationWorkPlace;
	/** The agent whose request the alert tells: this build opens it where Work
	 * answers it, and a build before it the pane (#4173). */
	agent?: string;
}

/** The person's conversation with an agent in Work, where its backend keeps
 * the agent's messages (#3105). */
export interface NotificationWorkPlace {
	organization: string;
	conversation: string;
}

/** Work itself for a group, or, for an agent without a pane, its conversation
 * or the agent whose request the alert tells. */
export type NotificationWorkTarget = (NotificationWorkPlace | {
	organization?: never;
	conversation?: never;
	agent?: string;
}) & {
	/** The window that sent the alert, which opens it while it is there. */
	windowLabel?: string;
};

/** A team message a click on its alert opens. */
export interface NotificationConversationTarget {
	/** The window that sent the alert, which opens it while it is there. */
	windowLabel?: string;
	organization: string;
	conversation: string;
	seq: number;
	/** The root of the thread the message is a reply in. */
	thread?: number;
}

/** Where a click on a notification takes the person, as the native route
 * carries it (`desktop_notification::NotificationTarget`). */
export type NotificationTarget =
	| ({ kind: "pane" } & NotificationPaneTarget)
	| ({ kind: "conversation" } & NotificationConversationTarget)
	| ({ kind: "work" } & NotificationWorkTarget);

export interface NotificationActivation {
	activationId: string;
	target: NotificationTarget;
}

export type NotificationClickQaScenario =
	| "cold-start"
	| "minimized"
	| "multi-window"
	| "owner-change";

export type NotificationClickQaPresentation =
	| "terminating"
	| "minimized"
	| "hidden";

export interface NotificationClickQaContext {
	runId: string;
	scenario: NotificationClickQaScenario;
	paneTarget: NotificationPaneTarget;
	expectedTarget: NotificationPaneTarget;
	initialDesktopId: string;
	initialPanelId: string;
	authorize: boolean;
	stage?: NotificationClickQaStage;
}

export type NotificationClickQaStage =
	| "preparing"
	| "dispatched"
	| "armed"
	| "completed"
	| "skipped"
	| "failed";

export interface NotificationClickQaJournal {
	stage: NotificationClickQaStage;
	reason?: string | null;
}

export interface NotificationClickQaObservation {
	windowLabel: string;
	activeSpaceId: string;
	/** @deprecated Use `activeSpaceId`. */
	activeDesktopId?: string;
	panelId: string;
	panelActiveCount: number;
	activationQueueEmpty: boolean;
	window: {
		visible: boolean;
		minimized: boolean;
		focused: boolean;
	};
}

export const NOTIFICATION_ACTIVATION_AVAILABLE_EVENT =
	"notification:activation-available";

/** What the system says about Dure's notifications, as the app's own
 * adapter reads it (`desktop_notification.rs`). */
export const notificationStatus = () =>
	invoke<NativeNotificationStatus>("notification_status");

/** Asks the system to let Dure notify, where it has that question. */
export const notificationRequestAuthorization = () =>
	invoke<NativeNotificationStatus>("notification_request_authorization");

export const notificationDispatch = (
	title: string,
	body: string,
	sound?: string,
	eventId?: string,
	target?: NotificationTarget,
) =>
	invoke<NotificationDispatchReceipt>("notification_dispatch", {
		title,
		body,
		sound: sound || null,
		...(eventId ? { eventId } : {}),
		...(target ? { target } : {}),
	});

/** What a withdrawal took back: bundled Dure on macOS, and the app on Linux
 * and Windows can. */
export interface NotificationWithdrawReceipt {
	supported: boolean;
	withdrawn: number;
}

/** Takes delivered notifications back off the system's list, by the exact
 * event ids they were dispatched with. */
export const notificationWithdraw = (eventIds: readonly string[]) =>
	invoke<NotificationWithdrawReceipt>("notification_withdraw", { eventIds });

export const notificationActivationTake = () =>
	invoke<NotificationActivation | null>("notification_activation_take");

export const notificationOpenSettings = () =>
	invoke<void>("notification_open_settings");

export const notificationClickQaContext = () =>
	invoke<NotificationClickQaContext>("notification_click_qa_context");

export const notificationClickQaTargetReady = (runId: string) =>
	invoke<void>("notification_click_qa_target_ready", { runId });

export const notificationClickQaTargetIsReady = (
	runId: string,
	windowLabel: string,
) =>
	invoke<boolean>("notification_click_qa_target_is_ready", {
		runId,
		windowLabel,
	});

export const notificationClickQaAuthorize = (runId: string) =>
	invoke<string>("notification_click_qa_authorize", {
		runId,
		explicitUserOptIn: true,
	});

export const notificationClickQaBegin = (
	runId: string,
	scenario: NotificationClickQaScenario,
) =>
	invoke<NotificationClickQaJournal>("notification_click_qa_begin", {
		runId,
		scenario,
	});

export const notificationClickQaArm = (
	runId: string,
	presentation: NotificationClickQaPresentation,
	activePanelId: string,
) =>
	invoke<NotificationClickQaJournal>("notification_click_qa_arm", {
		runId,
		presentation,
		activePanelId,
	});

export const notificationClickQaComplete = (
	runId: string,
	observation: NotificationClickQaObservation,
) =>
	invoke<NotificationClickQaJournal>("notification_click_qa_complete", {
		runId,
		observation,
	});

export const notificationClickQaFail = (runId: string, reason: string) =>
	invoke<NotificationClickQaJournal>("notification_click_qa_fail", {
		runId,
		reason,
	});

export const notificationClickQaExit = (runId: string) =>
	invoke<void>("notification_click_qa_exit", { runId });

/** IPC 자체 실패도 호출자에게 typed receipt로 돌려준다. 알림 이벤트는 대부분
 * fire-and-forget이므로 reject를 그대로 두면 사용자에게도, 진단 화면에도 안 보인다. */
export function notificationBackendFailure(
	error: unknown,
): NotificationDispatchReceipt {
	return {
		accepted: false,
		authorization: "unknown",
		sender: "unknown",
		bundleIdentifier: "io.hebbian.ade",
		presentation: "unknown",
		reason: "backend-error",
		detail: String(error),
	};
}
