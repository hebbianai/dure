import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import { ReleasedTerminalWatch } from "@/components/terminal/ReleasedTerminalWatch";
import { hmuxPaneOwnerId } from "@/lib/hmux/hmuxPaneRetirement";
import { notifyTerminalEnded } from "@/lib/terminal/terminalEndedNotice";
import { useSavedLocalTerminals } from "@/lib/workspace/layout/useSavedLocalTerminals";
import { whileAlertingWindow } from "@/lib/workspace/window/alertingWindow";
import { thisWindowShows } from "@/lib/workspace/window/spaceWindow";
import type { Space } from "@/types";

function UnopenedSpaceWatch({ spaceId }: { spaceId: string }) {
	return useSavedLocalTerminals(spaceId).map(({ panelId, sessionId, binding }) => (
		<ReleasedTerminalWatch
			key={panelId}
			sessionId={sessionId}
			binding={binding}
			// The pane's own surface, as its view attaches it once it is mounted.
			surfaceId={hmuxPaneOwnerId(
				getCurrentWebviewWindow().label,
				spaceId,
				panelId,
			)}
			onHmuxSessionExit={(receipt) => notifyTerminalEnded(sessionId, receipt)}
		/>
	));
}

/** Follows the free terminals of the Spaces this window has not mounted, so
 * that a program in one still alerts: a mounted Space's panes do that
 * themselves. Every window has such Spaces, so only the one that shows the
 * app's alerts does it. A Space with a window of its own is followed there.
 * A terminal over SSH is left out: Dure connects to a server once the person
 * opens a pane on it. */
export function UnopenedSpaceWatches({
	spaces,
	mounted,
}: {
	spaces: readonly Space[];
	mounted: readonly string[];
}) {
	const [alerting, setAlerting] = useState(false);
	useEffect(
		() =>
			whileAlertingWindow(() => {
				setAlerting(true);
				return () => setAlerting(false);
			}),
		[],
	);
	if (!alerting) return null;
	return spaces
		.filter((space) => !mounted.includes(space.id) && thisWindowShows(space))
		.map((space) => <UnopenedSpaceWatch key={space.id} spaceId={space.id} />);
}
