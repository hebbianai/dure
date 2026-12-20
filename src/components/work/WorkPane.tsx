import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkList } from "@/components/work/WorkList";
import { useWorkPreview } from "@/lib/work/workPreview";

/** The Work tab's sidebar panel: the Work list beside the selected agent in
 * the main area; the new screen's list while it is turned on (#2863). */
export function WorkPane() {
	return useWorkPreview() ? <WorkConversationList className="flex-1" /> : <WorkList className="flex-1" />;
}
