// Bring Automations forward for a schedule that waits for the person.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

export function showSchedules(): void {
	useWindowSidebarStore.getState().showTab("automations");
}
