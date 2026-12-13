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

type PaneRecoveries = readonly HmuxPaneRecoveryReport[];

/** How long a pane may go on saying it recovers while this window has yet to
 * learn of the session the main window brought back. */
export const RESTORED_SESSION_WAIT_MS = 10_000;

function isRecoveryReport(value: unknown): value is HmuxPaneRecoveryReport {
	if (!value || typeof value !== "object") return false;
	const { paneHealthId, recoveryId, state, reason } = value as Record<
		string,
		unknown
	>;
	return (
		validIdentifier(paneHealthId, 1_024) &&
		validIdentifier(recoveryId) &&
		(state === "restored" ||
			((state === "running" || state === "failed") && validIdentifier(reason)))
	);
}

/** Holds each recovery until the main window says how it went. */
function holdPaneRecoveries(): MainWindowFactHolder<PaneRecoveries> {
	/** Every recovery the latest publication names, without a hold on one that
	 * was settled before this window followed: what its pane has shown since is
	 * newer. */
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
	const apply = (reports: PaneRecoveries) => {
		for (const recovery of takeUnnamed(reports)) recovery.end();
		for (const report of reports) {
			const { paneHealthId, recoveryId, state } = report;
			if (!known.has(recoveryId)) {
				const isNews = state === "running" || (state === "failed" && following);
				known.set(
					recoveryId,
					isNews
						? beginHmuxPaneRecovery(paneHealthId, report.reason)
						: undefined,
				);
			}
			if (state === "failed") known.get(recoveryId)?.fail(report.reason);
			// The new session reaches this window through the shared store, often
			// later than this publication.
			if (state === "restored") {
				known.get(recoveryId)?.restoredElsewhere(RESTORED_SESSION_WAIT_MS);
			}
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
			({ recoveryId, state }, index) =>
				recoveryId === right[index]?.recoveryId &&
				state === right[index]?.state,
		),
	vouches: (reports) => reports.some(({ state }) => state === "running"),
	// How a recovery was settled stays true; nothing goes on with the others.
	withdrawn: (reports) => reports.filter(({ state }) => state !== "running"),
	parse: (payload) =>
		Array.isArray(payload) && payload.every(isRecoveryReport)
			? payload
			: undefined,
	hold: holdPaneRecoveries,
});
