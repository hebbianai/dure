// Opens one of Work's rows from outside Work's screen (#3098): the menu bar
// item's rows, and the quick message box's agents whose own box only Work
// shows.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** Brings Work forward, selecting a row only when the alert names one. */
export async function openWorkRow(row?: {
	key: string;
	/** Where its backend keeps the person's conversation with it, once there
	 * is one. */
	place?: WorkConversationPlace;
}): Promise<void> {
	if (row?.place) return openWorkConversation(row.place);
	await bringWindowForward();
	useWorkNewStore.getState().close();
	if (row) useWorkConversationStore.getState().select(row.key);
	// As a conversation opens: a folded sidebar stays folded.
	useWindowSidebarStore.getState().setTab("work");
}
