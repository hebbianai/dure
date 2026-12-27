import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useState } from "react";
import { ReleasedTerminalWatch } from "@/components/terminal/ReleasedTerminalWatch";
import { hmuxPaneOwnerId } from "@/lib/hmux/hmuxPaneRetirement";
import { notifyTerminalEnded } from "@/lib/terminal/terminalEndedNotice";
import { useSpacesOtherWindowsMount } from "@/lib/workspace/desktop/useSpacesOtherWindowsMount";
import { useSavedLocalTerminals } from "@/lib/workspace/layout/useSavedLocalTerminals";
import { whileAlertingWindow } from "@/lib/workspace/window/alertingWindow";
import { thisWindowShows } from "@/lib/workspace/window/spaceWindow";
import type { Space } from "@/types";

function UnopenedSpaceWatch({ spaceId }: { spaceId: string }) {
	return useSavedLocalTerminals(spaceId).map((terminal) => (
		<ReleasedTerminalWatch
			key={terminal.panelId}
			sessionId={terminal.sessionId}
			binding={terminal.binding}
			// The pane's own surface, as its view attaches it once it is mounted.
			surfaceId={hmuxPaneOwnerId(
				getCurrentWebviewWindow().label,
				spaceId,
				terminal.panelId,
			)}
			onHmuxSessionExit={(receipt) => {
				// Its pane closes without a word once it is mounted.
				if (terminal.closeOnSuccess && receipt.exitCode === 0) return;
				notifyTerminalEnded(terminal.sessionId, receipt);
			}}
		/>
	));
}

/** Follows the free terminals of the Spaces this window has not mounted, as a
 * mounted Space's panes do themselves. The periodic session check
 * (managedControlPlaneObservation) also reads the status of most of them, but
 * it cannot tell a program that ended from a terminal somebody closed, and it
 * rests while the window is hidden. Every window has such Spaces, so only the
 * one that shows the app's alerts does it, and not for a Space another window
 * has mounted: that window follows it itself, and knows what the person has
 * seen there. A terminal over SSH is left out: Dure connects to a server once
 * the person opens a pane on it. */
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
	const elsewhere = useSpacesOtherWindowsMount(getCurrentWebviewWindow().label);
	if (!alerting) return null;
	return spaces
		.filter(
			(space) =>
				!mounted.includes(space.id) &&
				!elsewhere.includes(space.id) &&
				thisWindowShows(space),
		)
		.map((space) => <UnopenedSpaceWatch key={space.id} spaceId={space.id} />);
}
