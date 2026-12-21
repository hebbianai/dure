import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { turnWorkPreview, workPreviewOn } from "@/lib/work/workPreview";

/** Open Work on the classic columns surface (`WorkColumnsMain`), which native
 * Work QA probes drive through `useWorkViewStore` and `[data-work-column]`. */
export function openWorkColumnsForQa(): void {
	if (workPreviewOn()) turnWorkPreview();
	if (useWorkNewStore.getState().open) useWorkNewStore.getState().close();
	useWindowSidebarStore.getState().setTab("work");
}
