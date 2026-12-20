// The app icon's badge: how many agents a human is blocking, the count the
// Next up chip leads with, and the team space's unread direct messages and
// mentions; an agent of both counts once, as unread (#2970). The badge belongs to the whole app rather than to a window, so
// the window that shows the app's alerts keeps it (alertingWindow.ts), as it
// keeps attention notifications.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { DEFAULT_NOTIFY_PREFS } from "@/lib/settings/notifyPrefs";
import { needYouOnly } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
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
	const unread = useTeamUnread.getState();
	const needsYou = needYouOnly(
		readNextUp().needsYou.map((entry) => entry.agentId),
		unread,
	);
	const waiting = needsYou + unread.channels + unread.agents;
	return appIconBadgeCount(waiting, prefs.appIconBadge);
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
	// The same facts the needs-person map reads. Session metadata changes with
	// every output; while its exit capsules stay the same, the cached map and
	// so the badge stay as they were.
	const stopApp = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.notifyPrefs !== previous.notifyPrefs ||
			state.hmuxSessionMetadata !== previous.hmuxSessionMetadata
		) {
			sync();
		}
	});
	const stopAttention = useAgentAttention.subscribe((state, previous) => {
		if (
			state.displayStates !== previous.displayStates ||
			state.waitingSince !== previous.waitingSince
		) {
			sync();
		}
	});
	const stopTeam = useTeamUnread.subscribe(sync);
	return () => {
		stopApp();
		stopAttention();
		stopTeam();
	};
}
