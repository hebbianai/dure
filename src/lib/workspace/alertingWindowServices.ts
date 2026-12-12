// What the window that shows the app's alerts runs while it does
// (alertingWindow.ts): main while it is open, otherwise the full window torn
// out first. A person may close main and go on in a torn-out window, and the
// agents' alerts, the app icon's Needs you badge and clicks on alerts go on
// there.
import { installAgentAttentionNotifier } from "@/lib/agents/agentAttentionNotifier";
import { installAppIconBadge } from "@/lib/agents/appIconBadge";
import { installManagedAgentSemanticObserverRuntime } from "@/lib/agents/managedAgentSemanticObserverRuntime";
import { installNotificationActivationHandler } from "@/lib/settings/notificationActivation";
import { startWindowServices } from "@/lib/workspace/windowServices";

interface AlertingWindowServices {
	installAttentionNotifier(): () => void;
	installAppIconBadge(): () => void;
	installNotificationActivation(): () => void;
}

const alertingWindowServices: AlertingWindowServices = {
	installAttentionNotifier: installAgentAttentionNotifier,
	installAppIconBadge: () => installAppIconBadge(),
	installNotificationActivation: installNotificationActivationHandler,
};

/** The app's alerts: each agent's attention episodes as notifications, the
 * app icon's Needs you badge, and the pane a click on an alert opens. */
export function startAlertingWindowServices(
	services: AlertingWindowServices = alertingWindowServices,
): () => void {
	return startWindowServices("alerting-window services", (own) => {
		own(services.installAttentionNotifier());
		own(services.installAppIconBadge());
		own(services.installNotificationActivation());
	});
}

interface MainStandInServices {
	installHostObservation(): () => void;
}

const mainStandInServices: MainStandInServices = {
	installHostObservation: () => installManagedAgentSemanticObserverRuntime(),
};

/** What the alerts read that only main observes otherwise, for a torn-out
 * window that shows them while main is closed: each managed agent's Host.
 * Main observes it among its global services, where what it sees also feeds
 * main's runtime projection; that stays main's. */
export function startMainStandInServices(
	services: MainStandInServices = mainStandInServices,
): () => void {
	return startWindowServices("main stand-in services", (own) => {
		own(services.installHostObservation());
	});
}
