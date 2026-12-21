// What the Work list and the conversation title offer
// beside the agent's own menu, as data: the list draws these in order and
// runs each by its `action`. A new entry is added here.
import { t } from "@/lib/i18n";

export type WorkRowMenuAction = "pin" | "unpin" | "mute" | "unmute" | "showInSpace" | "copySessionId";

export interface WorkRowMenuEntry {
	readonly action: WorkRowMenuAction;
	readonly label: string;
}

export interface WorkRowMenuContext {
	/** One of this app's agents: the rest of its menu applies to it. */
	readonly appAgent: boolean;
	/** The header already has a control for opening the agent's pane. */
	readonly inHeader?: boolean;
	readonly hasSessionId?: boolean;
	readonly pinned?: boolean;
	/** Whether the person muted its alerts; unknown for an agent this app
	 * doesn't list. */
	readonly notificationsMuted?: boolean;
}

/** The entries of a row, in the order they show. A conversation whose agent
 * this app doesn't list has only what works without the agent's record. */
export function workRowMenuEntries(context: WorkRowMenuContext): readonly WorkRowMenuEntry[] {
	const entries: WorkRowMenuEntry[] = [];
	if (context.appAgent) {
		entries.push(
			context.pinned
				? { action: "unpin", label: t("workspace.pane.unpin") }
				: { action: "pin", label: t("workspace.pane.pin") },
		);
		if (context.inHeader && context.hasSessionId) {
			entries.push({ action: "copySessionId", label: t("work.conversation.copySessionId") });
		}
		if (!context.inHeader) {
			entries.push({ action: "showInSpace", label: t("work.detail.showInSpace") });
		}
	}
	if (context.appAgent && context.notificationsMuted !== undefined) {
		entries.push(
			context.notificationsMuted
				? { action: "unmute", label: t("agents.notifications.unmute") }
				: { action: "mute", label: t("agents.notifications.mute") },
		);
	}
	return entries;
}
