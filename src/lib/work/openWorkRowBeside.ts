import type { WorkConversationRow } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { clearWorkReminder } from "@/lib/work/workListActions";

/** Opens a row of the new Work screen's list (#2651) beside the open
 * conversations of this window: before the one at `at`, at the right end
 * without it. Opened, it is no reminder any more, as a row that is clicked. */
export function openWorkRowBeside(row: WorkConversationRow, at?: number): void {
	clearWorkReminder(row);
	useWorkConversationStore.getState().openBeside(row.key, at);
}
