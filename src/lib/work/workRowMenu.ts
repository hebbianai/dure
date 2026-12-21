// What a right-click on a row of the new Work screen's list (#2965) offers
// beside the agent's own menu, as data: the list draws these in order and
// runs each by its `action`. A new entry is added here.
import { t } from "@/lib/i18n";

export type WorkRowMenuAction = "openBeside" | "mute" | "unmute" | "showInSpace";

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
}

/** The entries of a row, in the order they show. A conversation whose agent
 * this app doesn't list has only what works without the agent's record. */
export function workRowMenuEntries(context: WorkRowMenuContext): readonly WorkRowMenuEntry[] {
	// Every row has a conversation's place, with or without the agent's record.
	const entries: WorkRowMenuEntry[] = [{ action: "openBeside", label: t("work.conversations.openBeside") }];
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
	return entries;
}
