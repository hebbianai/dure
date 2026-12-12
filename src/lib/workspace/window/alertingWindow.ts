// The one window that shows an app-wide alert. The main window does while it
// is open, hidden or not. A person may close it and go on in a window torn
// out of it; the oldest full window open then takes its place, so an alert
// still comes. Which window it is is asked when an alert is due: windows
// open and close in between, and two that both take it for a moment show
// one notification still, since the adapter shows each event id once. What
// that window keeps running while it alerts starts and stops with it.
import {
	getAllWebviewWindows,
	getCurrentWebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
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

/** The app's windows as this window sees them. */
export interface OpenWindows {
	/** This window's label. */
	readonly own: string;
	/** The labels of every window open now. */
	labels(): Promise<readonly string[]>;
	/** Calls back each time a window opens or closes. */
	listenChanged(onChange: () => void): Promise<() => void>;
}

/** Tauri's own events: a window and its webview were created, and a window
 * was destroyed. The last is sent to that window only, so it is heard here
 * with no target; by then the window is no longer listed. */
const WINDOW_CHANGED_EVENTS = [
	"tauri://window-created",
	"tauri://webview-created",
	"tauri://destroyed",
] as const;

function tauriOpenWindows(): OpenWindows {
	return {
		own: getCurrentWebviewWindow().label,
		labels: async () =>
			(await getAllWebviewWindows()).map((window) => window.label),
		listenChanged: async (onChange) => {
			const listening = await Promise.allSettled(
				WINDOW_CHANGED_EVENTS.map((event) => listenWhenReady(event, onChange)),
			);
			const stops = listening.flatMap((result) =>
				result.status === "fulfilled" ? [result.value] : [],
			);
			const stopAll = () => {
				for (const stop of stops) stop();
			};
			const failed = listening.find((result) => result.status === "rejected");
			if (failed) {
				stopAll();
				throw failed.reason;
			}
			return stopAll;
		},
	};
}

/** Whether this window shows app-wide alerts now. */
export async function isAlertingWindow(
	windows: OpenWindows = tauriOpenWindows(),
): Promise<boolean> {
	// Main is listed for as long as it runs: no need to ask.
	if (windows.own === MAIN_WINDOW_LABEL) return true;
	return alertingWindowLabel(await windows.labels()) === windows.own;
}

/** Why this window shows the app's alerts: it is main, or it stands in for
 * main while main is closed. */
export type AlertingWindowRole = "main" | "stand-in";

/**
 * Runs `start` while this window shows app-wide alerts, and the cleanup it
 * returns once another window takes that over, or as this stops. Main runs it
 * for its whole life. A torn-out window asks again each time a window opens
 * or closes, so it starts when main closes and stops when main is back.
 */
export function whileAlertingWindow(
	start: (role: AlertingWindowRole) => () => void,
	windows: OpenWindows = tauriOpenWindows(),
): () => void {
	if (windows.own === MAIN_WINDOW_LABEL) return start("main");
	let running: (() => void) | undefined;
	let stopped = false;
	let asked = 0;
	const stopRunning = () => {
		const stop = running;
		running = undefined;
		try {
			stop?.();
		} catch (error) {
			console.error("[alerting window] could not stop", error);
		}
	};
	const settle = async () => {
		const question = ++asked;
		const labels = await windows.labels().catch(() => undefined);
		// Only the latest answer counts, and a failed one changes nothing.
		if (stopped || question !== asked || labels === undefined) return;
		const alerting = alertingWindowLabel(labels) === windows.own;
		if (alerting && !running) {
			try {
				running = start("stand-in");
			} catch (error) {
				console.error("[alerting window] could not start", error);
			}
		} else if (!alerting && running) {
			stopRunning();
		}
	};
	let stopListening: (() => void) | undefined;
	void windows
		.listenChanged(() => void settle())
		.then(
			(stop) => {
				if (stopped) return stop();
				stopListening = stop;
				// A window that opened or closed while this subscribed counts too.
				void settle();
			},
			(error) =>
				console.error("[alerting window] cannot follow windows", error),
		);
	void settle();
	return () => {
		stopped = true;
		stopListening?.();
		stopListening = undefined;
		stopRunning();
	};
}
