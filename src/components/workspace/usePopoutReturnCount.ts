import type { DockviewApi } from "dockview-react";
import { useCallback, useSyncExternalStore } from "react";
import { panePopoutReturnCount } from "@/lib/workspace/window/popoutReturnPlacement";

/** Count of panes this pane's Return button will return (1, 2, ...), or null
 *  when another pane holds the popout window's single Return action. Subscribes
 *  to Dockview only while the enclosing popout window delegates Return. */
export function usePopoutReturnCount(
	enabled: boolean,
	panelId: string,
	containerApi: DockviewApi,
): number | null {
	const subscribe = useCallback(
		(notify: () => void) => {
			if (!enabled) return () => {};
			const subscriptions = [
				typeof containerApi.onDidLayoutChange === "function"
					? containerApi.onDidLayoutChange(notify)
					: undefined,
				typeof containerApi.onDidAddPanel === "function"
					? containerApi.onDidAddPanel(notify)
					: undefined,
				typeof containerApi.onDidRemovePanel === "function"
					? containerApi.onDidRemovePanel(notify)
					: undefined,
				typeof containerApi.onDidMaximizedGroupChange === "function"
					? containerApi.onDidMaximizedGroupChange(notify)
					: undefined,
				typeof containerApi.onDidActivePanelChange === "function"
					? containerApi.onDidActivePanelChange(notify)
					: undefined,
			];
			return () => {
				for (const sub of subscriptions) sub?.dispose();
			};
		},
		[enabled, containerApi],
	);
	const getSnapshot = useCallback(
		() => (enabled ? panePopoutReturnCount(containerApi, panelId) : null),
		[enabled, containerApi, panelId],
	);
	return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
