import type { DockviewApi } from "dockview-react";
import { requestDesktopPrewarm } from "@/lib/workspace/desktop/desktopPrewarm";
import {
	getDockview,
	waitForDesktopDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { thisWindowShows } from "@/lib/workspace/window/spaceWindow";
import { useStore } from "@/store";

/** The Dockview of a Space, mounted behind what is on screen when this window
 * hasn't opened the Space yet. Nothing comes to the front. Undefined for a
 * Space that is gone, that only its own window shows, or that doesn't mount in
 * time. */
export async function mountSpace(
	spaceId: string,
	timeoutMs?: number,
): Promise<DockviewApi | undefined> {
	const mounted = getDockview(spaceId);
	if (!mounted) {
		const space = useStore.getState().spaces.find((row) => row.id === spaceId);
		if (!space || !thisWindowShows(space)) return undefined;
	}
	// Also for a mounted one, which then stays while the command works in it.
	requestDesktopPrewarm(spaceId);
	if (mounted) return mounted;
	return waitForDesktopDockview(spaceId, timeoutMs);
}
