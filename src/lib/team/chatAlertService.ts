// Team chat alerts over one window's team client store: the notifier fed by
// the store's watch, with the app's notification preferences, the views
// every window says it shows, and the one window that sends app-wide alerts.
// Every full window runs it; only that window sends, and only it catches
// up on what came while the app was closed and keeps this computer's marks.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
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
import { listenChatViews, windowChatViews } from "@/lib/team/chatViews";
import {
	isPausedTeamClient,
	servesPersonalWhilePaused,
} from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { OrganizationId } from "@/lib/team/teamModel";
import { isAlertingWindow } from "@/lib/workspace/window/alertingWindow";

/** Whether team chat was off in this window since its alerts last ran. */
let offMeanwhile = false;

export function installChatAlerts(
	store: TeamClientStore,
	client: Pick<TeamClient, "query">,
): () => void {
	// Team chat off, none of its workspaces alerts. On again, nothing from
	// before or meanwhile alerts there (#1853): the first catch-up there
	// only marks. This computer's personal workspace, which that switch
	// leaves on, alerts all along (#2651).
	const paused = isPausedTeamClient(client);
	const teamOffMeanwhile = offMeanwhile && !paused;
	offMeanwhile = paused;
	if (paused && !servesPersonalWhilePaused(client)) return () => {};
	const personal = (organization: OrganizationId) =>
		store.getState().workspaces.get(organization)?.workspace.personal === true;
	const stopViews = listenChatViews(windowChatViews);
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
			const state = store.getState().workspaces.get(organization);
			if (!state) return;
			// Marks only against a list that is there: none would let them go.
			writeAlertMarks(
				organization,
				{ ...(state.listed.size > 0 ? { marks } : {}), alerted },
				state.listed.keys(),
			);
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
		marksFirst: (organization) =>
			teamOffMeanwhile && !personal(organization),
		notifier,
	});
	return () => {
		stopViews();
		stopCatchUp();
		stopWatched();
		stopHeld();
		notifier.stop();
	};
}
