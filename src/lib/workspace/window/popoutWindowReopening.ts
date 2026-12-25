import { getAllWebviewWindows } from "@tauri-apps/api/webviewWindow";
import { isDesktopWorkspaceWindowLabel } from "@/lib/workspace/desktop/desktopVisibilityLease";
import {
	isLayoutWithoutPanes,
	panelsFromLayout,
} from "@/lib/workspace/layout/layoutLifecycle";
import {
	MAIN_WINDOW_LABEL,
	popoutWindowLabel,
} from "@/lib/workspace/window/windowLabel";
import { openPopoutWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

let started = false;

/** Once the app's saved state has loaded, the main window gives every popout
 *  Space that holds panes its window back and removes the popout Spaces left
 *  empty. Quitting returns a popout window's panes to the Space they came
 *  from; an app that restarted for an update, was ended, or whose return
 *  failed leaves them in a Space that no window shows. It runs once for each
 *  load of the page. */
export function startPopoutWindowReopening(): () => void {
	const reopen = () => {
		if (started || !useStore.persist.hasHydrated()) return;
		started = true;
		void reopenPopoutWindows();
	};
	const stop = useStore.persist.onFinishHydration(reopen);
	reopen();
	return stop;
}

/** Opens the window of each popout Space that holds panes and that no window
 *  shows: neither its own, nor this one, which a person can turn to such a
 *  Space from the Space list. A popout Space whose saved layout holds no pane
 *  is removed while no other window shows Spaces: in one that does, a move may
 *  be opening it now. */
export async function reopenPopoutWindows(): Promise<void> {
	let labels: string[];
	try {
		labels = (await getAllWebviewWindows()).map((window) => window.label);
	} catch (error) {
		console.error("[popout windows] not reopened", error);
		return;
	}
	const alone = !labels.some(
		(label) =>
			label !== MAIN_WINDOW_LABEL && isDesktopWorkspaceWindowLabel(label),
	);
	for (const { id, kind, name } of useStore.getState().spaces) {
		if (kind !== "popout") continue;
		try {
			const state = useStore.getState();
			if (labels.includes(popoutWindowLabel(id)) || state.activeSpaceId === id)
				continue;
			const layout = state.layouts[id];
			if (panelsFromLayout(layout).length > 0) await openPopoutWindow(id, name);
			else if (alone && isLayoutWithoutPanes(layout)) state.removeSpace(id);
		} catch (error) {
			console.error(`[popout window:${id}] not reopened`, error);
		}
	}
}
