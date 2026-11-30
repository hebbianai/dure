import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

export function useSidebarShortcut() {
	useCatalogShortcuts("capture", [
		{
			id: "toggle-sidebar",
			// The file editor keeps its save command; Terminal first keeps the
			// chord for a focused terminal.
			yieldTo: ["code-editor", "terminal-first"],
			// Holding the chord toggles once and still types nothing.
			ignoreRepeat: true,
			stopPropagation: true,
			run: () => {
				useWindowSidebarStore.getState().toggle();
			},
		},
	]);
}
