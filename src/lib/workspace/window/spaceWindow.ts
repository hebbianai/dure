import { currentWindowLabel } from "@/lib/platform/windowBroadcast";
import { createBroadcast } from "@/lib/state/broadcast";
import { spaceWindowAccepts } from "@/lib/workspace/window/windowLabel";
import type { Space } from "@/types";

/** Whether this window may show `space`. A popout Space lives only in its own
 *  window (`spaceWindowAccepts`): shown by a second one, its panes are in two
 *  places, and they can no longer be returned or moved. A regular Space is not
 *  judged here. Where there is no window to tell apart, as outside the app,
 *  and for a popout Space whose ID can name no window, the page that asks is
 *  the only place that can show it. */
export function thisWindowShows(space: Pick<Space, "id" | "kind">): boolean {
	if (space.kind !== "popout") return true;
	const label = currentWindowLabel();
	if (label === undefined) return true;
	try {
		return spaceWindowAccepts(space, label);
	} catch {
		return true;
	}
}

const requests = createBroadcast<string>();

/** Asks for the window of a Space that this window does not show, for a
 *  person who goes to that Space from here. The store, which decides what a
 *  window shows, cannot open windows itself: the code that opens them reads
 *  the store (`startSpaceWindowRequests` in windows.ts listens). */
export function requestSpaceWindow(spaceId: string): void {
	requests.publish(spaceId);
}

export function onSpaceWindowRequest(
	listener: (spaceId: string) => void,
): () => void {
	return requests.subscribe(listener);
}
