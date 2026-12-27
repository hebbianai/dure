import { createContext, useContext } from "react";
import { useWorkspaceRuntimeActive } from "@/components/workspace/WorkspaceRuntimeContext";

/** Whether the pane around this is its group's shown tab
 * (`activateOnPointerDown` says so). Outside a pane there is no tab. */
export const PaneShownContext = createContext(true);

/** Whether a person can see this: its tab is the shown one and its Space is
 * on screen. A hidden tab and a hidden Space both stay mounted. */
export function useShownToPerson(): boolean {
	const pane = useContext(PaneShownContext);
	return useWorkspaceRuntimeActive() && pane;
}
