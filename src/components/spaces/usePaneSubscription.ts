import { useCallback } from "react";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { subscribeDockviewRegistration } from "@/lib/workspace/dock/dockviewRegistration";
import { useStore } from "@/store";

export function usePaneSubscription(
	activeSpaceId: string,
	observeFocus = false,
) {
	// A move commits the durable layouts before projecting into Dockview. Observe
	// the subsequent Dockview publication too: a Zustand selector cannot observe
	// mutable live pane objects without another store update.
	return useCallback(
		(listener: () => void) => {
			let layout: { dispose(): void } | undefined;
			let focus: { dispose(): void } | undefined;
			const attach = () => {
				layout?.dispose();
				focus?.dispose();
				const api = getDockview(activeSpaceId);
				layout = api?.onDidLayoutChange(listener);
				if (observeFocus) focus = api?.onDidActivePanelChange(listener);
				listener();
			};
			const stopStore = useStore.subscribe((state, previous) => {
				if (state.layouts !== previous.layouts) listener();
			});
			const stopRegistration = subscribeDockviewRegistration((id) => {
				if (id === activeSpaceId) attach();
			});
			attach();
			return () => {
				focus?.dispose();
				stopStore();
				stopRegistration();
				layout?.dispose();
			};
		},
		[activeSpaceId, observeFocus],
	);
}
