// The one window that shows an app-wide alert. The main window does while it
// is open, hidden or not. A person may close it and go on in a window torn
// out of it; the oldest full window open then takes its place, so an alert
// still comes. Which window it is is asked when an alert is due: windows
// open and close in between, and two that both take it for a moment show
// one notification still, since the adapter shows each event id once.
import {
	getAllWebviewWindows,
	getCurrentWebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import {
	MAIN_WINDOW_LABEL,
	tornOutWindowOpened,
} from "@/lib/workspace/window/windowLabel";

/** The window among `labels` that shows app-wide alerts: main, or else the
 * full window torn out first. */
export function alertingWindowLabel(
	labels: readonly string[],
): string | undefined {
	if (labels.includes(MAIN_WINDOW_LABEL)) return MAIN_WINDOW_LABEL;
	return labels
		.flatMap((label) => {
			const opened = tornOutWindowOpened(label);
			return opened ? [{ label, opened }] : [];
		})
		.sort((a, b) => a.opened[0] - b.opened[0] || a.opened[1] - b.opened[1])[0]
		?.label;
}

/** Whether this window shows app-wide alerts now. */
export async function isAlertingWindow(): Promise<boolean> {
	const own = getCurrentWebviewWindow().label;
	const labels = (await getAllWebviewWindows()).map((window) => window.label);
	return alertingWindowLabel(labels) === own;
}
