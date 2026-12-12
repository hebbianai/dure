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
import { isFullDesktopWindowLabel } from "@/lib/workspace/window/windowLabel";

const MAIN_WINDOW_LABEL = "main";
const TORN_OUT = /^win-(\d+)-(\d+)$/;

/** The window among `labels` that shows app-wide alerts: main, or else the
 * full window torn out first. */
export function alertingWindowLabel(
	labels: readonly string[],
): string | undefined {
	if (labels.includes(MAIN_WINDOW_LABEL)) return MAIN_WINDOW_LABEL;
	const opened = (label: string) => {
		const [, ms, count] = TORN_OUT.exec(label) ?? [];
		return [Number(ms), Number(count)] as const;
	};
	return labels.filter(isFullDesktopWindowLabel).sort((a, b) => {
		const [msA, countA] = opened(a);
		const [msB, countB] = opened(b);
		return msA - msB || countA - countB;
	})[0];
}

/** Whether this window shows app-wide alerts now. */
export async function isAlertingWindow(): Promise<boolean> {
	const own = getCurrentWebviewWindow().label;
	const labels = (await getAllWebviewWindows()).map((window) => window.label);
	return alertingWindowLabel(labels) === own;
}
