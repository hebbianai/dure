// Team chat alerts over one window's team client store: the notifier fed by
// the store's watch, with the app's notification preferences, the views
// every window says it shows, and the one window that sends app-wide alerts.
// Every full window runs it; only that window sends, and only it catches
// up on what came while the app was closed and keeps this computer's marks.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { registerWindowWorkCheckpoint } from "@/lib/persistence/windowWorkCheckpoint";
import {
	notifyPrefs,
	systemNotify,
	systemWithdraw,
} from "@/lib/settings/notify";
import { startChatAlertCatchUp } from "@/lib/team/chatAlertCatchUp";
import {
	pruneAlertMarks,
	readAlertMarks,
	writeAlertMarks,
} from "@/lib/team/chatAlertMarks";
import { createChatAlertNotifier } from "@/lib/team/chatAlertNotifier";
import { senderName } from "@/lib/team/chatAlerts";
import { followWindowChatViews, windowChatViews } from "@/lib/team/chatViews";
import { isPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { isAlertingWindow } from "@/lib/workspace/window/alertingWindow";

/** Whether team chat was off in this window since its alerts last ran. */
let offMeanwhile = false;

/** Coalesce mark-only writes during message bursts while flushing immediately
 * whenever an alert was actually delivered or the window hides/stops. */
const ALERT_MARKS_COALESCE_MS = 2_000;

function mergeAlertMarks(
	previous: ReadonlyMap<string, number> | undefined,
	next: ReadonlyMap<string, number> | undefined,
): ReadonlyMap<string, number> | undefined {
	if (!previous) return next;
	if (!next) return previous;
	const merged = new Map(previous);
	for (const [conversation, seq] of next) {
		merged.set(conversation, Math.max(merged.get(conversation) ?? -1, seq));
	}
	return merged;
}

export function installChatAlerts(
	store: TeamClientStore,
	client: Pick<TeamClient, "query">,
): () => void {
	// Off, nothing alerts. On again, nothing from before or meanwhile
	// alerts (#1853): the first catch-up only marks.
	if (isPausedTeamClient(client)) {
		offMeanwhile = true;
		return () => {};
	}
	const marksFirst = offMeanwhile;
	offMeanwhile = false;
	const stopViews = followWindowChatViews();
	let stopped = false;
	const initializedOrgs = new Set<string>();
	const pendingMarks = new Map<
		string,
		{ marks?: ReadonlyMap<string, number>; timer: ReturnType<typeof setTimeout> }
	>();
	const flushMarks = (organization: string) => {
		const pending = pendingMarks.get(organization);
		if (!pending) return;
		clearTimeout(pending.timer);
		pendingMarks.delete(organization);
		const state = store.getState().workspaces.get(organization);
		if (!state) return;
		writeAlertMarks(
			organization,
			{ ...(state.listed.size > 0 && pending.marks ? { marks: pending.marks } : {}) },
			state.listed.keys(),
		);
	};
	const flushAllMarks = () => {
		for (const organization of [...pendingMarks.keys()]) flushMarks(organization);
	};
	if (typeof window !== "undefined") {
		window.addEventListener("pagehide", flushAllMarks);
	}
	const unregisterCheckpoint = registerWindowWorkCheckpoint(async () => {
		flushAllMarks();
		return () => {};
	});
	const wanted = () => {
		const prefs = notifyPrefs();
		return prefs.enabled && prefs.teamMessages;
	};
	const sends = () => isAlertingWindow().catch(() => false);
	const notifier = createChatAlertNotifier({
		wanted,
		inView: (place) =>
			notifyPrefs().suppressWhenVisible && windowChatViews.shows(place),
		sends,
		notify: ({ title, body, eventId, opens }) =>
			systemNotify(title, body, {
				eventId,
				// This window sent it and opens it, while it is there.
				target: {
					kind: "conversation",
					...opens,
					windowLabel: getCurrentWebviewWindow().label,
				},
			}),
		withdraw: (eventIds) => void systemWithdraw(eventIds),
		sender: (organization, author) =>
			senderName(store.getState().workspaces.get(organization), author),
		readPeople: (organization) => void store.readPeople(organization),
		workspace: (organization) => store.getState().workspaces.get(organization),
		keep: (organization, { marks, alerted }) => {
			if (stopped) return;
			const state = store.getState().workspaces.get(organization);
			if (!state) return;
			let firstRun = false;
			if (!initializedOrgs.has(organization)) {
				if (readAlertMarks(organization) === undefined) firstRun = true;
				else initializedOrgs.add(organization);
			}
			// Persist immediately when an alert was delivered (crash cannot repeat it)
			// or on a workspace's first run (so a watch refresh within 2s sees marks).
			if ((alerted && alerted.length > 0) || (firstRun && marks)) {
				const pending = pendingMarks.get(organization);
				if (pending) {
					clearTimeout(pending.timer);
					pendingMarks.delete(organization);
				}
				const combinedMarks = mergeAlertMarks(pending?.marks, marks);
				// Marks only against a list that is there: none would let them go.
				writeAlertMarks(
					organization,
					{
						...(state.listed.size > 0 ? { marks: combinedMarks } : {}),
						...(alerted && alerted.length > 0 ? { alerted } : {}),
					},
					state.listed.keys(),
				);
				if (state.listed.size > 0 && combinedMarks) {
					initializedOrgs.add(organization);
				}
				return;
			}
			// Fixed-window throttling: keep the existing timer so sustained message
			// bursts still flush at least every ALERT_MARKS_COALESCE_MS.
			const existing = pendingMarks.get(organization);
			if (existing) {
				existing.marks = mergeAlertMarks(existing.marks, marks);
				return;
			}
			const timer = setTimeout(
				() => flushMarks(organization),
				ALERT_MARKS_COALESCE_MS,
			);
			pendingMarks.set(organization, {
				marks,
				timer,
			});
		},
	});
	const stopWatched = store.observeWatched(notifier.observe);
	const stopHeld = store.subscribe(notifier.recheck);
	const stopCatchUp = startChatAlertCatchUp({
		state: store.getState,
		subscribe: store.subscribe,
		query: (organization, query) => client.query(organization, query),
		sends,
		wanted,
		stored: (organization) => readAlertMarks(organization),
		prune: (joined) => pruneAlertMarks(joined),
		marksFirst,
		notifier,
	});
	return () => {
		stopped = true;
		unregisterCheckpoint();
		if (typeof window !== "undefined") {
			window.removeEventListener("pagehide", flushAllMarks);
		}
		stopViews();
		stopCatchUp();
		stopWatched();
		stopHeld();
		notifier.stop();
		flushAllMarks();
	};
}
