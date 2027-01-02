// What the Work list and the conversation title offer
// beside the agent's own menu, as data: the list draws these in order and
// runs each by its `action`. A new entry is added here.
import { t } from "@/lib/i18n";

export type WorkRowMenuAction =
	| "resume" | "retryStart" | "removeStart" | "pin" | "unpin" | "movePinUp" | "movePinDown"
	| "copySessionId" | "openBeside" | "mute" | "unmute" | "openWindow"
	| "read" | "unread" | "copy" | "copyAgentId" | "hide" | "restore" | "delete";

export interface WorkRowMenuEntry {
	readonly action: WorkRowMenuAction;
	readonly label: string;
	/** It can't be chosen now, and its label says why. */
	readonly disabled?: boolean;
}

export interface WorkRowMenuContext {
	/** One of this app's agents: the rest of its menu applies to it. */
	readonly appAgent: boolean;
	/** Start or Resume comes first, before the agent's own entries. */
	readonly resumeLabel?: string;
	/** Its agent never started (#3532): it can be tried again or removed, or
	 * only removed. */
	readonly failedStart?: "retry" | "remove";
	/** The title offers the session ID. The list offers the conversation ID. */
	readonly inHeader?: boolean;
	readonly hasSessionId?: boolean;
	/** A direct conversation can identify an agent even without a local record. */
	readonly hasAgentId?: boolean;
	readonly pinned?: boolean;
	/** Set while the row stands in the Pinned group: whether it can move up or down there. */
	readonly pinMove?: { readonly up: boolean; readonly down: boolean };
	/** Whether the person muted its alerts; unknown for an agent this app
	 * doesn't list. */
	readonly notificationsMuted?: boolean;
	readonly hasWindow: boolean;
	/** Absent before the first message. */
	readonly unread?: boolean;
	readonly hidden: boolean;
	readonly canHide: boolean;
	/** The main area has room for it beside the open conversations. */
	readonly roomBeside: boolean;
}

/** The entries of a row, in the order they show. A conversation whose agent
 * this app doesn't list has only what works without the agent's record. */
export function workRowMenuEntries(context: WorkRowMenuContext): readonly WorkRowMenuEntry[] {
	const entries: WorkRowMenuEntry[] = [];
	const addAgentId = () => {
		if (context.hasAgentId) entries.push({ action: "copyAgentId", label: t("work.conversation.copyAgentId") });
	};
	if (context.appAgent && context.resumeLabel) entries.push({ action: "resume", label: context.resumeLabel });
	if (context.failedStart === "retry") entries.push({ action: "retryStart", label: t("common.retry") });
	if (context.appAgent) {
		entries.push(context.pinned
			? { action: "unpin", label: t("workspace.pane.unpin") }
			: { action: "pin", label: t("workspace.pane.pin") });
		if (!context.inHeader && context.pinned && context.pinMove) {
			entries.push(
				{ action: "movePinUp", label: t("work.row.moveUp"), disabled: !context.pinMove.up },
				{ action: "movePinDown", label: t("work.row.moveDown"), disabled: !context.pinMove.down },
			);
		}
		if (context.inHeader && context.hasSessionId) {
			entries.push({ action: "copySessionId", label: t("work.conversation.copySessionId") });
		}
	}
	if (context.inHeader) addAgentId();
	if (!context.inHeader && context.unread !== undefined) {
		entries.push(context.unread
			? { action: "read", label: t("work.row.markRead") }
			: { action: "unread", label: t("work.row.markUnread") });
	}
	// Every row has a place among the open conversations, with or without
	// the agent's record. The title is of one that is open already.
	if (!context.inHeader) {
		entries.push(
			context.roomBeside
				? { action: "openBeside", label: t("work.conversations.openBeside") }
				: { action: "openBeside", label: t("work.conversations.noRoomBeside"), disabled: true },
		);
	}
	if (context.appAgent && context.hasWindow) {
		entries.push({ action: "openWindow", label: t("common.openInNewWindow") });
	}
	if (context.appAgent && context.notificationsMuted !== undefined) {
		entries.push(
			context.notificationsMuted
				? { action: "unmute", label: t("agents.notifications.unmute") }
				: { action: "mute", label: t("agents.notifications.mute") },
		);
	}
	if (context.inHeader) return entries;
	if (context.unread !== undefined) {
		entries.push({ action: "copy", label: t("sessions.actions.copyConversationId") });
	}
	addAgentId();
	if (context.hidden) entries.push({ action: "restore", label: t("work.row.restore") });
	else if (context.canHide) entries.push({ action: "hide", label: t("common.hideFromList") });
	if (context.appAgent) entries.push({ action: "delete", label: t("common.deleteAgent") });
	else if (context.failedStart) entries.push({ action: "removeStart", label: t("common.removeAgent") });
	return entries;
}
