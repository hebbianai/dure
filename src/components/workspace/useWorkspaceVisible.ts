import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { useWorkspaceRuntimeActive } from "@/components/workspace/WorkspaceRuntimeContext";

/** The active Space stays active when its window is covered. Work that only
 * draws the Space can wait until both are visible. */
export function useWorkspaceVisible(): boolean {
	const active = useWorkspaceRuntimeActive();
	const visible = useDocumentVisible();
	return active && visible;
}
