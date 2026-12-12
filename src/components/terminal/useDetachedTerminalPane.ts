import { useMemo } from "react";
import { usePaneActions } from "@/components/workspace/usePaneActions";

/** What a terminal pane answers while no terminal is mounted in it. Its status
 * card, its Agent's large window, a background tab, a hidden window and a
 * frozen Space all take the terminal away and leave the pane, its session and
 * the actions its header and panel offer. The panel that owns the pane stands
 * for it here; a mounted terminal's own status speaks instead. */
export function useDetachedTerminalPane(
	paneId: string,
	context?: string,
): void {
	const entry = useMemo(
		() => ({
			paneId,
			status: "detached" as const,
			...(context ? { context } : {}),
			actions: {},
		}),
		[paneId, context],
	);
	usePaneActions(paneId, entry);
}
