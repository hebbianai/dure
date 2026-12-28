import { useCallback } from "react";
import { useWorkspaceRuntimeActive } from "@/components/workspace/WorkspaceRuntimeContext";
import { claimComposerPlace } from "@/lib/ui/composerClearance";

/** Keep notices off visible chat controls. A Space behind another keeps its size. */
export function useComposerPlace(visible = true) {
	const active = useWorkspaceRuntimeActive();
	const onScreen = active && visible;
	return useCallback(
		(element: HTMLElement | null) => (element && onScreen ? claimComposerPlace(element) : undefined),
		[onScreen],
	);
}
