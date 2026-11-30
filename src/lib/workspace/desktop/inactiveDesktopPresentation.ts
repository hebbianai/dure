// Whether an inactive desktop shell may leave style/layout/paint work.
//
// Inactive Workspace shells keep Dockview and non-terminal pane-local state.
// TerminalView unmounts the terminal subtree of a frozen shell first, while a
// warm shell keeps its structured terminal attachments. content-visibility:
// hidden removes the remaining shell from style/layout/paint in both cases;
// a retained terminal never publishes canonical geometry from that skipped
// state (StructuredTerminalView allows it only on the active desktop); the
// next ResizeObserver delivery after the reveal finishes its geometry. That
// also holds for a terminal that first mounts inside a skipped shell, so
// terminal construction needs no guard of its own.
//
// mountSettled covers the short window after mount in which Dockview restores
// its first layout and still reads real geometry.
//
// Engines without content-visibility ignore the property: frozen shells still
// fall back to visibility:hidden, warm shells stay laid out off-screen.

/** Time Dockview gets to restore its first layout before a shell may skip. */
export const INACTIVE_DESKTOP_MOUNT_SETTLE_MS = 2_000;

export function inactiveDesktopSkipsRendering(state: {
	active: boolean;
	mountSettled: boolean;
}): boolean {
	return !state.active && state.mountSettled;
}
