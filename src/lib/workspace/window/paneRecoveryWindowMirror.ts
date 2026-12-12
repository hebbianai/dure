// The main window's pane recoveries, shown by every other window.
//
// Dure brings lost sessions back from the main window only. Every other window
// holds each recovery as one of its own, so its pane says so from the same
// record as a pane in the main window (#1614).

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
import { withSecondaryWindowTimeout } from "@/lib/workspace/window/secondaryWindowOperation";

type PaneRecoveries = readonly HmuxPaneRecoveryReport[];

/** How long a recovery that is over may wait for this window to read what it
 * left. */
export const PANE_RECOVERY_END_WAIT_MS = 5_000;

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

/** Holds each recovery until the main window says how it went. */
function holdPaneRecoveries(
	catchUp: () => Promise<void>,
): MainWindowFactHolder<PaneRecoveries> {
	/** Every recovery the latest publication names, without a hold on one that
	 * had given up before this window followed: what its pane has shown since
	 * is newer. */
	const known = new Map<string, HmuxPaneRecovery | undefined>();
	let following = false;
	/** Lets go of every recovery these reports don't name. */
	const takeUnnamed = (reports: PaneRecoveries): HmuxPaneRecovery[] => {
		const named = new Set(reports.map(({ recoveryId }) => recoveryId));
		return [...known].flatMap(([recoveryId, recovery]) => {
			if (named.has(recoveryId)) return [];
			known.delete(recoveryId);
			return recovery ? [recovery] : [];
		});
	};
	/** The main window commits the pane's new session before it ends the
	 * recovery. Until this window has read that, its pane still shows the lost
	 * session, so the recovery is not over here. */
	const endOnceRead = async (recoveries: readonly HmuxPaneRecovery[]) => {
		await withSecondaryWindowTimeout(
			"recovered session read",
			catchUp(),
			PANE_RECOVERY_END_WAIT_MS,
		).catch(() => {});
		for (const recovery of recoveries) recovery.end();
	};
	const apply = (reports: PaneRecoveries) => {
		const over = takeUnnamed(reports);
		if (over.length > 0) void endOnceRead(over);
		for (const { paneHealthId, recoveryId, reason, running } of reports) {
			if (!known.has(recoveryId)) {
				known.set(
					recoveryId,
					running || following
						? beginHmuxPaneRecovery(paneHealthId, reason)
						: undefined,
				);
			}
			if (!running) known.get(recoveryId)?.fail(reason);
		}
		following = true;
	};
	const releaseAll = () => {
		for (const recovery of takeUnnamed([])) recovery.end();
		following = false;
	};
	return { apply, releaseAll };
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
	// How a recovery gave up stays true; nothing goes on with the others.
	withdrawn: (reports) => reports.filter(({ running }) => !running),
	parse: (payload) =>
		Array.isArray(payload) && payload.every(isRecoveryReport)
			? payload
			: undefined,
	hold: holdPaneRecoveries,
});
