import {
	beginHmuxPaneRecovery,
	type HmuxPaneRecovery,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { durableAppStorage } from "@/store";

/** Recover panes one at a time. Each shows as recovering from now until its
 * own turn ends, wherever its Space is and however the turn goes: restored,
 * given up or found to need nothing. Only `fail` leaves a word behind. */
export async function recoverPanesInTurn<
	Pane extends { desktopId: string; panelId: string },
>(
	panes: readonly Pane[],
	reason: string,
	recover: (pane: Pane, fail: HmuxPaneRecovery["fail"]) => Promise<void>,
): Promise<void> {
	const turns = panes.map((pane) => ({
		pane,
		recovery: beginHmuxPaneRecovery(
			hmuxPaneHealthId(pane.desktopId, pane.panelId),
			reason,
		),
	}));
	try {
		for (const { pane, recovery } of turns) {
			await recover(pane, recovery.fail);
			// Another window learns the pane's new session from the durable store,
			// so it has to be there by the time that window hears the turn is over.
			await durableAppStorage.flush().catch(() => {});
			recovery.end();
		}
	} finally {
		for (const { recovery } of turns) recovery.end();
	}
}
