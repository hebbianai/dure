// The app's windows as one window sees them: which are open, and when one
// opens or closes.
import {
	getAllWebviewWindows,
	getCurrentWebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import { listenWhenReady } from "@/lib/platform/tauriBridge";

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

export function tauriOpenWindows(): OpenWindows {
	return {
		// Read when asked: a caller that only follows the windows needs no label.
		get own() {
			return getCurrentWebviewWindow().label;
		},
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
