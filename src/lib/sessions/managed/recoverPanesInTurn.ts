import {
	beginHmuxPaneRecovery,
	type HmuxPaneRecovery,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";

export interface PaneLocation {
	desktopId: string;
	panelId: string;
}

/** Recover sessions one at a time. Every pane of each shows as recovering from
 * now until its own turn ends, wherever its Space is and however the turn goes:
 * restored, given up or found to need nothing. `recover` resolves whether there
 * is a new session. Only `fail` leaves a word behind. */
export async function recoverInTurn<
	Subject extends { panes: readonly PaneLocation[] },
>(
	subjects: readonly Subject[],
	reason: string,
	recover: (
		subject: Subject,
		fail: HmuxPaneRecovery["fail"],
	) => Promise<boolean>,
): Promise<void> {
	const turns = subjects.map((subject) => ({
		subject,
		recoveries: subject.panes.map((pane) =>
			beginHmuxPaneRecovery(
				hmuxPaneHealthId(pane.desktopId, pane.panelId),
				reason,
			),
		),
	}));
	try {
		for (const { subject, recoveries } of turns) {
			const recovered = await recover(subject, (...cause) => {
				for (const recovery of recoveries) recovery.fail(...cause);
			});
			for (const recovery of recoveries) {
				if (recovered) recovery.restored();
				else recovery.end();
			}
		}
	} finally {
		for (const { recoveries } of turns) {
			for (const recovery of recoveries) recovery.end();
		}
	}
}

/** Recover sessions that have one pane each, one at a time. */
export function recoverPanesInTurn<Pane extends PaneLocation>(
	panes: readonly Pane[],
	reason: string,
	recover: (pane: Pane, fail: HmuxPaneRecovery["fail"]) => Promise<boolean>,
): Promise<void> {
	return recoverInTurn(
		panes.map((pane) => ({ pane, panes: [pane] })),
		reason,
		({ pane }, fail) => recover(pane, fail),
	);
}
