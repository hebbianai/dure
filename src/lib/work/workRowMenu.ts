// What a right-click on a row of the new Work screen's list (#2965) offers
// beside the agent's own menu, as data: the list draws these in order and
// runs each by its `action`. A new entry is added here.
import { t } from "@/lib/i18n";

export type WorkRowMenuAction =
	| "pin" | "unpin"
	| "openBeside"
	| "mute" | "unmute" | "openWindow"
	| "read" | "unread" | "copy" | "hide" | "restore" | "delete";

export interface WorkRowMenuEntry {
	readonly action: WorkRowMenuAction;
	readonly label: string;
	/** It can't be chosen now, and its label says why. */
	readonly disabled?: boolean;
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
	/** The main area has room for it beside the open conversations. */
	readonly roomBeside: boolean;
	/** Whether the person pinned its agent; absent for a conversation that
	 * names no agent. */
	readonly pinned?: boolean;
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
	if (context.pinned !== undefined) {
		entries.push(context.pinned
			? { action: "unpin", label: t("workspace.pane.unpin") }
			: { action: "pin", label: t("workspace.pane.pin") });
	}
	// Every row has a place among the open conversations, with or without
	// the agent's record.
	entries.push(
		context.roomBeside
			? { action: "openBeside", label: t("work.conversations.openBeside") }
			: { action: "openBeside", label: t("work.conversations.noRoomBeside"), disabled: true },
	);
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
	if (context.unread !== undefined) {
		entries.push({ action: "copy", label: t("sessions.actions.copyConversationId") });
	}
	if (context.hidden) entries.push({ action: "restore", label: t("work.row.restore") });
	else if (context.canHide) entries.push({ action: "hide", label: t("common.hideFromList") });
	if (context.appAgent) entries.push({ action: "delete", label: t("common.deleteAgent") });
	return entries;
}
