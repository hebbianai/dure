import { useEffect } from "react";
import {
	WorkConversationSource,
	WorkDirectConversation,
} from "@/components/work/WorkDirectConversation";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { WindowContentPainted } from "@/components/workspace/WindowContentPainted";
import { t } from "@/lib/i18n";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";

/** The Work view in the main area (#2651), in front of the Spaces deck
 * (which stays mounted behind it): the conversation of the row the list
 * shows, and its work beside it when asked, or the New composer when opened. */
export function WorkMain() {
	const { selected, waiting } = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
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
			{newOpen || (!selected && !waiting) ? (
				<section className="flex min-h-0 min-w-0 flex-1 flex-col">
					<header className="flex h-10 shrink-0 items-center border-b border-glass-hairline px-4">
						<h1 className="m-0 text-xs font-medium">{t("work.new.title")}</h1>
					</header>
					<WorkNewComposer
						onCancel={() => useWorkNewStore.getState().close()}
					/>
				</section>
			) : (
				<WorkConversationSource key={profile ?? ""} profile={profile}>
					<WorkDirectConversation
						key={selected?.key}
						row={selected}
						reading={waiting}
					/>
				</WorkConversationSource>
			)}
			{/* While Work is in front, it is what this window exists to show. */}
			<WindowContentPainted />
		</div>
	);
}
