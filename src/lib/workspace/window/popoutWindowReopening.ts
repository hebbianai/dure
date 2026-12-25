import { getAllWebviewWindows } from "@tauri-apps/api/webviewWindow";
import { isDesktopWorkspaceWindowLabel } from "@/lib/workspace/desktop/desktopVisibilityLease";
import {
	isLayoutWithoutPanes,
	panelsFromLayout,
} from "@/lib/workspace/layout/layoutLifecycle";
import { MAIN_WINDOW_LABEL } from "@/lib/workspace/window/windowLabel";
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

/** While the main window is the only one that shows Spaces, as it is when the
 *  app starts, opens the window of each popout Space that holds panes and
 *  removes each popout Space whose saved layout holds no pane. With another
 *  such window open nothing changes: it may show one of these Spaces, or be
 *  moving panes into one. A popout Space this window shows itself, which a
 *  person can turn it to from the Space list, is left alone. A window that
 *  comes back takes no keyboard: the person did not ask for it just now. */
export async function reopenPopoutWindows(): Promise<void> {
	if (!useStore.getState().spaces.some(({ kind }) => kind === "popout")) return;
	let labels: string[];
	try {
		labels = (await getAllWebviewWindows()).map((window) => window.label);
	} catch (error) {
		console.error("[popout windows] not reopened", error);
		return;
	}
	if (
		labels.some(
			(label) =>
				label !== MAIN_WINDOW_LABEL && isDesktopWorkspaceWindowLabel(label),
		)
	)
		return;
	for (const { id, kind, name } of useStore.getState().spaces) {
		if (kind !== "popout") continue;
		try {
			const state = useStore.getState();
			if (state.activeSpaceId === id) continue;
			const layout = state.layouts[id];
			if (panelsFromLayout(layout).length > 0)
				await openPopoutWindow(id, name, { focus: false });
			else if (isLayoutWithoutPanes(layout)) state.removeSpace(id);
		} catch (error) {
			console.error(`[popout window:${id}] not reopened`, error);
		}
	}
}
