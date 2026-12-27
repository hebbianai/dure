import type { WorkConversationRow } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { clearWorkReminder } from "@/lib/work/workListActions";
import { useWorkNewStore } from "@/lib/work/workNewStore";

/** Opens a row of the new Work screen's list (#2651) beside the open
 * conversations of this window: before the one at `at`, at the right end
 * without it. Opened, it is no reminder any more, as a row that is clicked,
 * and it shows: the New view, which stands in the conversations' place,
 * closes with its note kept. */
export function openWorkRowBeside(row: WorkConversationRow, at?: number): void {
	useWorkNewStore.getState().close();
	clearWorkReminder(row);
	useWorkConversationStore.getState().openBeside(row.key, at);
}
