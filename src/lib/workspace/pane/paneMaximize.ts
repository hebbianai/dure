// Maximize a pane over the whole layout and restore it (#392).
//
// Dockview owns the mechanics: maximizing hides every other grid group in
// place and restoring shows them again with their sizes. The state is
// presentation only — saved layouts drop it (persistedPaneLayout.ts) — so a
// reload opens the layout normally.
import type { DockviewApi, IDockviewPanel } from "dockview-react";

type MaximizeSurface = Pick<
	DockviewApi,
	"hasMaximizedGroup" | "exitMaximizedGroup"
>;

/** Restore the layout if a pane is maximized. Returns whether one was.
 *
 * Projection doubles (cross-window moves, tests) may lack the maximize
 * surface; they never have a maximized pane. */
export function restoreMaximizedPane(
	api: Partial<MaximizeSurface> | undefined,
): boolean {
	if (
		typeof api?.hasMaximizedGroup !== "function" ||
		!api.hasMaximizedGroup()
	) {
		return false;
	}
	api.exitMaximizedGroup?.();
	return true;
}

/** The Maximize / Restore toggle shared by the pane header and the shortcut.
 *
 * While any pane is maximized the toggle restores it: every other grid pane is
 * covered then, so the only reachable target is the maximized pane itself or a
 * floating pane above it. Otherwise it maximizes `panel` (the active pane by
 * default) and makes it active. Only grid panes can cover the layout. */
export function toggleMaximizedPane(
	api: DockviewApi,
	panel: IDockviewPanel | undefined = api.activePanel,
): boolean {
	if (restoreMaximizedPane(api)) return true;
	if (panel?.group.api.location.type !== "grid") return false;
	panel.api.setActive();
	panel.api.maximize();
	return panel.api.isMaximized();
}

/** Whether a listing should present this pane as shown in its layout. A
 * maximized pane only covers its neighbours: they are still open, not hidden
 * (panes the user hid keep their own hidden records). */
export function paneShownInLayout(
	api: Partial<Pick<DockviewApi, "hasMaximizedGroup">> | undefined,
	panel: { readonly api: { readonly isVisible: boolean } },
): boolean {
	return panel.api.isVisible || api?.hasMaximizedGroup?.() === true;
}
