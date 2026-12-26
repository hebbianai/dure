// Brings Automations forward for a schedule that waits for the person (#3460).
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { resolveEffectiveInterfaceMode } from "@/lib/workspace/pane/interfaceMode";
import { useStore } from "@/store";

/** Where the mode has no Automations, the view stays: the question's card is
 * in the corner of each. */
export function showSchedules(): void {
	const { mode } = resolveEffectiveInterfaceMode(useStore.getState().uiPrefs.interfaceMode);
	if (mode === "pro") useWindowSidebarStore.getState().showTab("automations");
}
