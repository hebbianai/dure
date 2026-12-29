import type { WorkConversationRow } from "@/lib/work/conversationList";
import { hasRoomBeside } from "@/lib/work/openConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { clearWorkReminder } from "@/lib/work/workListActions";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";

/** Opens a row of the new Work screen's list (#2651) beside the open
 * conversations of this window: before the one at `at`, at the right end
 * without it. Opened, it is no reminder any more, as a row that is clicked,
 * and it shows: the New view, which stands in the conversations' place,
 * closes with its note kept. */
export function openWorkRowBeside(row: WorkConversationRow, at?: number): void {
	const open = useWorkConversationStore.getState();
	if (!hasRoomBeside(open, row.key, open.room)) return;
	useWorkNewStore.getState().close();
	useWorkStartQueueStore.getState().clearSelection();
	clearWorkReminder(row);
	open.openBeside(row.key, at);
}
