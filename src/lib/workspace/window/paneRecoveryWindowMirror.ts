// The main window's pane recoveries, shown by every other window.
//
// Dure brings lost sessions back from the main window only, for the Spaces any
// window shows. Every other window holds each running recovery as one of its
// own, so its pane says so from the same record as a pane in the main window
// (#1614).

import {
	beginHmuxPaneRecovery,
	type HmuxPaneRecovery,
	type HmuxPaneRecoveryReport,
	hmuxPaneRecoveryReports,
	subscribeHmuxPaneRecoveries,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { validIdentifier } from "@/lib/workspace/window/agentSessionWindowSource";
import {
	createMainWindowMirror,
	type MainWindowFactHolder,
} from "@/lib/workspace/window/mainWindowMirror";

type PaneRecoveries = readonly HmuxPaneRecoveryReport[];

function isRecoveryReport(value: unknown): value is HmuxPaneRecoveryReport {
	if (!value || typeof value !== "object") return false;
	const { paneHealthId, recoveryId, reason, running } = value as Record<
		string,
		unknown
	>;
	return (
		validIdentifier(paneHealthId, 1_024) &&
		validIdentifier(recoveryId) &&
		validIdentifier(reason) &&
		typeof running === "boolean"
	);
}

/** Holds each running recovery until the main window says how it went. One
 * that had already given up says nothing here: what this window's pane has
 * shown since is newer. */
function holdPaneRecoveries(): MainWindowFactHolder<PaneRecoveries> {
	const held = new Map<string, HmuxPaneRecovery>();
	const apply = (reports: PaneRecoveries) => {
		const named = new Set(reports.map(({ recoveryId }) => recoveryId));
		for (const [recoveryId, recovery] of held) {
			if (named.has(recoveryId)) continue;
			recovery.end();
			held.delete(recoveryId);
		}
		for (const { paneHealthId, recoveryId, reason, running } of reports) {
			const recovery = held.get(recoveryId);
			if (!running) recovery?.fail(reason);
			else if (!recovery) {
				held.set(recoveryId, beginHmuxPaneRecovery(paneHealthId, reason));
			}
		}
	};
	return { apply, releaseAll: () => apply([]) };
}

export const paneRecoveryWindowMirror = createMainWindowMirror<PaneRecoveries>({
	event: "dure://pane/mirrored-recoveries",
	read: hmuxPaneRecoveryReports,
	subscribe: subscribeHmuxPaneRecoveries,
	same: (left, right) =>
		left.length === right.length &&
		left.every(
			({ recoveryId, running }, index) =>
				recoveryId === right[index]?.recoveryId &&
				running === right[index]?.running,
		),
	vouches: (reports) => reports.some(({ running }) => running),
	withdrawn: () => [],
	parse: (payload) =>
		Array.isArray(payload) && payload.every(isRecoveryReport)
			? payload
			: undefined,
	hold: holdPaneRecoveries,
});
