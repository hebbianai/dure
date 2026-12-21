// What a right-click on a row of the new Work screen's list (#2965) offers
// beside the agent's own menu, as data: the list draws these in order and
// runs each by its `action`. A new entry is added here.
import { t } from "@/lib/i18n";

export type WorkRowMenuAction =
	| "openBeside"
	| "mute" | "unmute" | "showInSpace" | "openWindow"
	| "read" | "unread" | "copy" | "hide" | "restore" | "delete";

export interface WorkRowMenuEntry {
	readonly action: WorkRowMenuAction;
	readonly label: string;
}

export interface WorkRowMenuContext {
	/** One of this app's agents: the rest of its menu applies to it. */
	readonly appAgent: boolean;
	/** Whether the person muted its alerts; unknown for an agent this app
	 * doesn't list. */
	readonly notificationsMuted?: boolean;
	readonly hasWindow: boolean;
	/** Absent before the first message. */
	readonly unread?: boolean;
	readonly hidden: boolean;
	readonly canHide: boolean;
}

/** The entries of a row, in the order they show. A conversation whose agent
 * this app doesn't list has only what works without the agent's record. */
export function workRowMenuEntries(context: WorkRowMenuContext): readonly WorkRowMenuEntry[] {
	const entries: WorkRowMenuEntry[] = [];
	if (context.unread !== undefined) {
		entries.push(context.unread
			? { action: "read", label: t("work.row.markRead") }
			: { action: "unread", label: t("work.row.markUnread") });
	}
	// Every row has a place among the open conversations, with or without
	// the agent's record.
	entries.push({ action: "openBeside", label: t("work.conversations.openBeside") });
	if (context.appAgent && context.hasWindow) {
		entries.push({ action: "openWindow", label: t("common.openInNewWindow") });
	}
	if (context.appAgent) {
		entries.push({ action: "showInSpace", label: t("work.detail.showInSpace") });
	}
	if (context.appAgent && context.notificationsMuted !== undefined) {
		entries.push(
			context.notificationsMuted
				? { action: "unmute", label: t("agents.notifications.unmute") }
				: { action: "mute", label: t("agents.notifications.mute") },
		);
	}
	if (context.unread !== undefined) {
		entries.push({ action: "copy", label: t("sessions.actions.copyConversationId") });
	}
	if (context.hidden) entries.push({ action: "restore", label: t("work.row.restore") });
	else if (context.canHide) entries.push({ action: "hide", label: t("common.hideFromList") });
	if (context.appAgent) entries.push({ action: "delete", label: t("common.deleteAgent") });
	return entries;
}
