import { useEffect } from "react";
import { WorkConversationSource, WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { WindowContentPainted } from "@/components/workspace/WindowContentPainted";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** The Work view in the main area (#2651), in front of the Spaces deck
 * (which stays mounted behind it): the conversation of the row the list
 * shows, and its work beside it when asked. */
export function WorkMain() {
	const { selected, waiting } = useWorkConversations();
	const chosen = useWorkConversationStore((state) => state.selected);
	const opening = useWorkConversationStore((state) => state.opening);
	const select = useWorkConversationStore((state) => state.select);
	// What shows stays until the person picks another: read, it drops in the
	// list and takes nothing else with it. A conversation an alert asked for
	// becomes the one chosen once it shows, or once the list was read
	// without it.
	useEffect(() => {
		if (selected && (selected.key !== chosen || opening)) select(selected.key);
	}, [selected, chosen, opening, select]);
	const profile = selected?.direct?.source.profile;
	return (
		<div
			data-slot="work-main"
			className="pane-card-surface absolute inset-0 flex overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
		>
			<WorkConversationSource key={profile ?? ""} profile={profile}>
				<WorkDirectConversation key={selected?.key} row={selected} reading={waiting} />
			</WorkConversationSource>
			{/* While Work is in front, it is what this window exists to show. */}
			<WindowContentPainted />
		</div>
	);
}
