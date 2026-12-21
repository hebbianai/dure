// The app icon's badge: the number of things that wait for the person
// (waitingCount.ts), which the menu bar item shows too. The badge belongs to
// the whole app rather than to a window, so the window that shows the app's
// alerts keeps it (alertingWindow.ts), as it keeps attention notifications.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { followWaitingCount, waitingCount } from "@/lib/agents/waitingCount";
import { DEFAULT_NOTIFY_PREFS } from "@/lib/settings/notifyPrefs";
import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";

/** Only the Dock draws the count. Linux launchers find the app by a desktop
 * file name the bundle does not share, and Windows takes an overlay icon. */
export function supportsAppIconBadge(
	platform: DesktopPlatform = detectDesktopPlatform(),
): boolean {
	return platform === "macos";
}

/** The badge for what waits for the person: the Needs you count and the
 * team space's unread direct messages and mentions. Zero clears it, since
 * the Dock would draw a "0"; results stay off it, as they stay quiet on the
 * chip. */
export function appIconBadgeCount(
	needsYou: number,
	enabled: boolean,
): number | undefined {
	return enabled && needsYou > 0 ? needsYou : undefined;
}

type SetAppIconBadge = (count: number | undefined) => Promise<void>;

const setWindowBadge: SetAppIconBadge = (count) =>
	getCurrentWindow().setBadgeCount(count);

function currentBadgeCount(): number | undefined {
	const prefs = { ...DEFAULT_NOTIFY_PREFS, ...useStore.getState().notifyPrefs };
	return appIconBadgeCount(waitingCount(), prefs.appIconBadge);
}

/** Keeps the badge on that count until cleanup. The first write
 * always lands, so a badge an earlier page load or another window left behind
 * does not outlive it. Cleanup leaves the badge to the window that keeps it
 * next: clearing it then could erase what that window already drew. */
export function installAppIconBadge({
	setBadge = setWindowBadge,
	platform = detectDesktopPlatform(),
}: { setBadge?: SetAppIconBadge; platform?: DesktopPlatform } = {}): () => void {
	if (!supportsAppIconBadge(platform)) return () => undefined;
	let shown: number | undefined | null = null;
	const show = (count: number | undefined) => {
		if (count === shown) return;
		shown = count;
		setBadge(count).catch((error) => {
			console.warn("[badge] could not update the app icon badge", error);
		});
	};
	const sync = () => show(currentBadgeCount());
	sync();
	const stopCount = followWaitingCount(sync);
	// Its own switch governs the badge alone.
	const stopPrefs = useStore.subscribe((state, previous) => {
		if (state.notifyPrefs !== previous.notifyPrefs) sync();
	});
	return () => {
		stopCount();
		stopPrefs();
	};
}
