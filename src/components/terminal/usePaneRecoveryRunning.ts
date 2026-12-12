import { useWorkspaceRuntimeDesktopId } from "@/components/workspace/WorkspaceRuntimeContext";
import { useHmuxPaneHealthPresentation } from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";

/** Whether the app is bringing this pane's lost session back by itself right
 * now, so what the pane says about the session can say that. */
export function usePaneRecoveryRunning(paneId: string | undefined): boolean {
	const desktopId = useWorkspaceRuntimeDesktopId();
	const health = useHmuxPaneHealthPresentation(
		hmuxPaneHealthId(desktopId, paneId ?? ""),
	);
	return health?.recoveryRunning ?? false;
}
