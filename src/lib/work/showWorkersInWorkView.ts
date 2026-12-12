import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";

/** Bring this window's Work view forward with a lead selected (an Agent's
 * id or a shell node's key) and the list of agents it manages open. It opens
 * no pane. */
export function showWorkersInWorkView(leadKey: string): void {
	const work = useWorkViewStore.getState();
	work.select(leadKey);
	work.setManagedOpen(true);
	useWindowSidebarStore.getState().setTab("work");
}
