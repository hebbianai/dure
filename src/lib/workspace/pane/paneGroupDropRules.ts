import type { DockviewApi } from "dockview-react";
import { readDragTypes } from "@/lib/platform/productDragPayload";

type PaneGroup = DockviewApi["groups"][number];

const OWN_GROUP_OVERLAY_KINDS = new Set(["content", "tab", "header_space"]);

function lockPaneGroup(group: PaneGroup): void {
	group.api.locked = true;
}

/**
 * A Dockview group is one pane in Dure, and drops follow from that for as
 * long as the Dockview lives:
 * - every group is locked, so a drop splits or rearranges panes and never
 *   stacks a second panel into one;
 * - a pane dragged over its own group suggests nothing there, since any
 *   split or drop lands where it started (owner feedback 2026-07-29). Drags
 *   from outside Dockview carry no Dockview data and keep their suggestions,
 *   and the root edge zones (kind `edge`) are left alone;
 * - drags from outside Dockview, such as the sidebar, are accepted so their
 *   overlay and drop work, except OS file drags: Tauri takes that drop, so
 *   Dockview never hears it and an accepted overlay would stay on screen.
 */
export function installPaneGroupDropRules(api: DockviewApi): void {
	api.onWillShowOverlay((event) => {
		if (!OWN_GROUP_OVERLAY_KINDS.has(event.kind)) return;
		const data = event.getData();
		if (data && event.group && data.groupId === event.group.id) {
			event.preventDefault();
		}
	});
	api.groups.forEach(lockPaneGroup);
	api.onDidAddGroup(lockPaneGroup);
	api.onUnhandledDragOver((event) => {
		if (
			"dataTransfer" in event.nativeEvent &&
			readDragTypes(event.nativeEvent).includes("Files")
		) {
			return;
		}
		event.accept();
	});
}
