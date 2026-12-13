import {
	beginHmuxPaneRecovery,
	type HmuxPaneRecovery,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";

/** Recover panes one at a time. Each shows as recovering from now until its
 * own turn ends, wherever its Space is and however the turn goes: restored,
 * given up or found to need nothing. `recover` resolves whether the pane has a
 * new session. Only `fail` leaves a word behind. */
export async function recoverPanesInTurn<
	Pane extends { desktopId: string; panelId: string },
>(
	panes: readonly Pane[],
	reason: string,
	recover: (pane: Pane, fail: HmuxPaneRecovery["fail"]) => Promise<boolean>,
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
			if (await recover(pane, recovery.fail)) recovery.restored();
			else recovery.end();
		}
	} finally {
		for (const { recovery } of turns) recovery.end();
	}
}
