// Team chat alerts over one window's team client store: the notifier fed by
// the store's watch, with the app's notification preferences, the views
// every window says it shows, and the one window that sends app-wide alerts.
// Every full window runs it; only that window sends.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { notifyPrefs, systemNotify } from "@/lib/settings/notify";
import { senderName } from "@/lib/team/chatAlerts";
import { createChatAlertNotifier } from "@/lib/team/chatAlertNotifier";
import { listenChatViews, windowChatViews } from "@/lib/team/chatViews";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { isAlertingWindow } from "@/lib/workspace/window/alertingWindow";

export function installChatAlerts(store: TeamClientStore): () => void {
	const stopViews = listenChatViews(windowChatViews);
	const notifier = createChatAlertNotifier({
		wanted: () => {
			const prefs = notifyPrefs();
			return prefs.enabled && prefs.teamMessages;
		},
		inView: (place) =>
			notifyPrefs().suppressWhenVisible && windowChatViews.shows(place),
		sends: () => isAlertingWindow().catch(() => false),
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
		sender: (organization, author) =>
			senderName(store.getState().workspaces.get(organization), author),
		readPeople: (organization) => void store.readPeople(organization),
		workspace: (organization) => store.getState().workspaces.get(organization),
	});
	const stopWatched = store.observeWatched(notifier.observe);
	const stopHeld = store.subscribe(notifier.recheck);
	return () => {
		stopViews();
		stopWatched();
		stopHeld();
		notifier.stop();
	};
}
