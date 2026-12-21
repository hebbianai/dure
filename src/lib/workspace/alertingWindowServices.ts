// What the window that shows the app's alerts runs while it does
// (alertingWindow.ts): main while it is open, otherwise the full window torn
// out first. A person may close main and go on in a torn-out window, and the
// agents' alerts, the app icon's Needs you badge, the menu bar item and the
// quick message shortcut go on there.
import { installAgentAttentionNotifier } from "@/lib/agents/agentAttentionNotifier";
import { installAgentMuteSync } from "@/lib/agents/agentMuteSync";
import { installAgentNoticeFeed } from "@/lib/agents/agentNoticeFeed";
import { installAppIconBadge } from "@/lib/agents/appIconBadge";
import { installManagedAgentSemanticObserverRuntime } from "@/lib/agents/managedAgentSemanticObserverRuntime";
import { publishHubAlertRules } from "@/lib/hub/alertRules";
import { followHostAlertChoices } from "@/lib/hub/hostAlertChoices";
import { hubPublishAlertRules, hubTellHostAlertChoices } from "@/lib/ipc/system";
import { installMenuBarItem } from "@/lib/menuBar/menuBarItem";
import { installQuickMessageHost } from "@/lib/quickMessage/quickMessageHost";
import { installQuickMessageShortcut } from "@/lib/quickMessage/quickMessageShortcut";
import type { AlertingWindowRole } from "@/lib/workspace/window/alertingWindow";
import { startWindowServices } from "@/lib/workspace/windowServices";

interface AlertingWindowServices {
	installAttentionNotifier(): () => void;
	/** Shows the notices of this computer's backend and of each server the
	 * agents run on, and tells each server's own phone hub the person's alert
	 * choices while that connection is open. */
	installNoticeFeed(): () => void;
	/** Keeps the app's mutes and each agent's backend in step. */
	installMutes(): () => void;
	/** Tells the backend's hub the alert rules it follows while the app is
	 * closed. */
	installAlertRules(): () => void;
	installAppIconBadge(): () => void;
	/** The menu bar item, or the tray icon, with the badge's number and Work's
	 * conversations (#3098). */
	installMenuBarItem(): () => void;
	/** Holds the quick message box's draft and Send, Work's own (#3098). */
	installQuickMessageHost(): () => void;
	/** Has the native side hold the saved key that opens the box (#3098). */
	installQuickMessageShortcut(): () => void;
	/** Observes each managed agent's Host for this window. */
	installHostObservation(): () => void;
}

const alertingWindowServices: AlertingWindowServices = {
	installAttentionNotifier: installAgentAttentionNotifier,
	installNoticeFeed: () => {
		const choices = followHostAlertChoices(hubTellHostAlertChoices);
		const stopFeed = installAgentNoticeFeed(choices);
		return () => {
			stopFeed();
			choices.stop();
		};
	},
	installMutes: () => installAgentMuteSync(),
	installAlertRules: () => publishHubAlertRules(hubPublishAlertRules),
	installAppIconBadge: () => installAppIconBadge(),
	installMenuBarItem: () => installMenuBarItem(),
	installQuickMessageHost: () => installQuickMessageHost(),
	installQuickMessageShortcut: () => installQuickMessageShortcut(),
	installHostObservation: () => installManagedAgentSemanticObserverRuntime(),
};

/** The app's alerts: each agent's attention episodes and agents' notices as
 * notifications, the rules the backend's hub follows for its own, the app
 * icon's Needs you badge and the menu bar item that shows the same number. */
export function startAlertingWindowServices(
	role: AlertingWindowRole,
	services: AlertingWindowServices = alertingWindowServices,
): () => void {
	return startWindowServices("alerting-window services", (own) => {
		own(services.installAttentionNotifier());
		// One window shows them, so a notice is shown once.
		own(services.installNoticeFeed());
		// A mute keeps these alerts quiet.
		own(services.installMutes());
		// The window the person changes them in may be the last one open, so
		// the rules go from here, not from main alone.
		own(services.installAlertRules());
		own(services.installAppIconBadge());
		own(services.installMenuBarItem());
		// Beside the menu bar item: the box is the app's, not a window's.
		own(services.installQuickMessageHost());
		// After the host, so the box the key opens has its draft's holder.
		own(services.installQuickMessageShortcut());
		// What the alerts read: main observes each managed agent's Host among
		// its global services, where it also feeds main's runtime projection.
		// A window standing in for main observes it for the alerts alone, once
		// they listen, so the first episode is not taken for a baseline.
		if (role === "stand-in") own(services.installHostObservation());
	});
}
