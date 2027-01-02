import { opensOnNew } from "./newAgentView";
import { type PushActivation, syncAlertActions } from "./pushActivation";
import type { SettingsPreferences } from "./settingsPreferences";

/**
 * Runs `start` once the document is visible: immediately when already shown,
 * or on the first `visibilitychange` that shows it. A background launch (such
 * as an iOS silent push wake) must not load listings, open conversations, or
 * raise read marks until the person actually opens the app (#5689).
 */
export function whenFirstShown(
	start: () => void,
	page: Pick<Document, "visibilityState" | "addEventListener" | "removeEventListener"> = document,
): () => void {
	let started = false;
	const run = () => {
		if (started || page.visibilityState === "hidden") return;
		started = true;
		page.removeEventListener("visibilitychange", run);
		start();
	};
	if (page.visibilityState === "hidden") {
		page.addEventListener("visibilitychange", run);
	} else {
		run();
	}
	return () => {
		started = true;
		page.removeEventListener("visibilitychange", run);
	};
}

/**
 * Defers the app's foreground startup sequence (reading saved stores and
 * hubs, syncing alert actions, opening New if flagged, and subscribing to
 * alert taps) until the page is first visible (#5689).
 */
export function startWhenFirstShown(options: {
	readonly disposed: () => boolean;
	readonly readSaved: () => Promise<void>;
	readonly settings: () => SettingsPreferences;
	readonly pushAlertActions: Parameters<typeof syncAlertActions>[1];
	readonly isHome: () => boolean;
	readonly openNew: () => void;
	readonly pushActivations: (onTap: (activation: PushActivation) => void) => Promise<void>;
	readonly tapAlert: (activation: PushActivation) => void;
	readonly storage?: Pick<Storage, "getItem" | "removeItem">;
	readonly page?: Pick<Document, "visibilityState" | "addEventListener" | "removeEventListener">;
}): () => void {
	return whenFirstShown(() => {
		void (async () => {
			await options.readSaved();
			if (options.disposed()) return;
			void syncAlertActions(options.settings(), options.pushAlertActions);
			try {
				if (options.isHome() && opensOnNew(options.storage ?? localStorage)) {
					options.openNew();
				}
			} catch {
				// New itself shows a saved-note read failure when opened. Never erase it.
			}
			// After the first read, so a tap that launched the app finds its row.
			// A shell that cannot listen leaves alerts opening the app as before.
			try {
				await options.pushActivations((activation) => options.tapAlert(activation));
			} catch {
				return;
			}
		})();
	}, options.page);
}
