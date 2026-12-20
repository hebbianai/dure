import { useMemo } from "react";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import { useStore } from "@/store";

/** The agent's pane whose launch pills its composer offers: the pane its
 * detail reveals, else one of its panes that is no pane to reveal, which is a
 * hidden one: hidden in place, it stays mounted and keeps publishing them.
 * Read from what each pane shows, so a pane since given to another agent is
 * never taken for this one's. */
export function useAgentLaunchPaneId(
	agentId: string,
	revealed: string | undefined,
): string | undefined {
	const layouts = useStore((state) => state.layouts);
	const spaces = useStore((state) => state.spaces);
	return useMemo(() => {
		if (revealed) return revealed;
		const spaceIds = new Set(spaces.map((space) => space.id));
		return agentPaneLocations(layouts, mountedDockviewEntries()).find(
			(pane) => pane.agentId === agentId && spaceIds.has(pane.desktopId),
		)?.panelId;
	}, [agentId, revealed, layouts, spaces]);
}
