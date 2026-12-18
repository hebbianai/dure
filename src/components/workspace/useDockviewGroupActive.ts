import { useCallback, useSyncExternalStore } from "react";
import type { DockviewPanelApi } from "dockview-react";

/**
 * Projects Dockview's group ownership onto the small pane chrome subtree.
 *
 * Consumers should render active presentation from this value instead of
 * matching `.dv-active-group` through the terminal DOM. The latter makes an
 * ancestor class change invalidate every xterm row in WebKit.
 */
export function useDockviewGroupActive(api: DockviewPanelApi): boolean {
  const subscribe = useCallback(
    (notify: () => void) => {
      // The group's own event: the panel's `onDidActiveGroupChange` starts from
      // "not active", so a panel added to the group in focus never reports
      // losing it.
      let group = api.group.api.onDidActiveChange(notify);
      const moved = api.onDidGroupChange(() => {
        group.dispose();
        group = api.group.api.onDidActiveChange(notify);
        notify();
      });
      return () => {
        moved.dispose();
        group.dispose();
      };
    },
    [api],
  );
  const getSnapshot = useCallback(() => api.isGroupActive === true, [api]);

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
