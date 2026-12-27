// The menu bar item on macOS, the tray icon on Windows and Linux (#3098). It
// belongs to the whole app rather than to a window, so the window that shows
// the app's alerts keeps it, as it keeps the app icon's badge
// (alertingWindowServices.ts). This keeps the native item on the menu's model
// (menuBarModel.ts) and opens what the person chooses in it.
import { waitingCount } from "@/lib/agents/waitingCount";
import { showSchedules } from "@/lib/automations/showSchedules";
import { runAppCommand } from "@/lib/commands/appCommandRunner";
import { currentLang, ensureLangLoaded } from "@/lib/i18n";
import { isTauri } from "@/lib/ipc/core";
import {
	type MenuBarNativeModel,
	type MenuBarPixels,
	menuBarShow,
	onMenuBarChosen,
} from "@/lib/ipc/menuBar";
import { quickMessageShow } from "@/lib/ipc/quickMessage";
import {
	MENU_BAR_ROWS,
	type MenuBarCopy,
	type MenuBarFacts,
	type MenuBarTarget,
	menuBarCopy,
	menuBarModel,
} from "@/lib/menuBar/menuBarModel";
import { drawMenuBarPicture, type MenuBarPicture } from "@/lib/menuBar/menuBarPictures";
import { disposableListener } from "@/lib/platform/disposableListener";
import { followHeldQuickMessageShortcut, heldQuickMessageShortcut } from "@/lib/quickMessage/quickMessageShortcut";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { followWorkListedRows, readWorkListedRows } from "@/lib/work/workListedRows";
import { type DesktopPlatform, detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** What the menu lists, beside the held shortcut, how it looks and its
 * words. */
type MenuBarList = Omit<MenuBarFacts, "quickMessageShortcut" | "look" | "copy">;

/** What decides how the pictures look. */
interface MenuBarLook {
	read(): { dark: boolean; pixelRatio: number };
	/** Calls `changed` when that may have changed, until the returned function
	 * is called. */
	follow(changed: () => void): () => void;
}

interface MenuBarItemDeps {
	platform?: DesktopPlatform;
	/** Whether a native side is there to show it. */
	available?: () => boolean;
	show?: (model: MenuBarNativeModel) => Promise<"shown" | "unavailable">;
	onChosen?: (chosen: (id: string) => void) => Promise<() => void>;
	draw?: (picture: MenuBarPicture) => Promise<MenuBarPixels>;
	/** What the menu lists, as the app holds it now. */
	read?: () => MenuBarList;
	/** Calls `changed` whenever what `read` reads may have changed, and keeps
	 * it current, until the returned function is called. */
	follow?: (changed: () => void) => () => void;
	/** The saved quick message shortcut while the native side says it holds
	 * it, and its changes. */
	held?: () => string | null;
	followHeld?: (changed: () => void) => () => void;
	look?: MenuBarLook;
	/** Calls `changed` when the app's language changes, once its words are
	 * there, until the returned function is called. */
	followLanguage?: (changed: () => void) => () => void;
	copy?: () => MenuBarCopy;
	/** Opens what a chosen row names. */
	open?: (target: MenuBarTarget) => Promise<void>;
	/** Runs a sync later, so a burst of changes builds the model once. */
	defer?: (run: () => void) => void;
}

/** Keeps the native item on the menu's model until the returned function is
 * called. A model is sent only when it changed, with every picture it names;
 * once the native side answers that it has no place for the item, nothing is
 * sent again. */
export function installMenuBarItem({
	platform = detectDesktopPlatform(),
	available = isTauri,
	show = menuBarShow,
	onChosen = onMenuBarChosen,
	draw = drawMenuBarPicture,
	read = readMenuBarList,
	follow = followWorkListedRows,
	held = heldQuickMessageShortcut,
	followHeld = followHeldQuickMessageShortcut,
	look = windowLook,
	followLanguage = followAppLanguage,
	copy = menuBarCopy,
	open = openMenuBarTarget,
	defer = (run) => setTimeout(run, 0),
}: MenuBarItemDeps = {}): () => void {
	if (!available()) return () => undefined;
	let over = false;
	let sent: string | undefined;
	let turn = 0;
	let pending = false;
	/** What the rows of the model last sent open. */
	let targets: Record<string, MenuBarTarget> = {};
	const pictures = new Map<string, Promise<MenuBarPixels>>();
	const picture = (key: string, each: MenuBarPicture) => {
		let drawn = pictures.get(key);
		if (!drawn) {
			drawn = draw(each).then((pixels) => {
				// The native side refuses a picture without pixels.
				if (!(pixels.width >= 1 && pixels.height >= 1 && pixels.rgba.length > 0)) {
					throw new Error(`the picture ${key} has no pixels`);
				}
				return pixels;
			});
			// One that failed is drawn again the next time.
			drawn.catch(() => pictures.delete(key));
			pictures.set(key, drawn);
		}
		return drawn;
	};

	const send = async () => {
		if (over) return;
		const model = menuBarModel({
			...read(),
			quickMessageShortcut: held(),
			look: { platform, ...look.read() },
			copy: copy(),
		});
		const signature = JSON.stringify(model.native);
		if (signature === sent) return;
		sent = signature;
		const mine = ++turn;
		let pixels: Record<string, MenuBarPixels>;
		try {
			pixels = Object.fromEntries(
				await Promise.all(
					Object.entries(model.pictures).map(async ([key, each]) => [key, await picture(key, each)] as const),
				),
			);
		} catch (error) {
			sent = undefined;
			console.warn("[menu-bar] could not draw the menu bar item's pictures", error);
			return;
		}
		// A later model went out while these were drawn.
		if (over || mine !== turn) return;
		targets = model.targets;
		try {
			if ((await show({ ...model.native, pictures: pixels })) === "unavailable") stop();
		} catch (error) {
			console.warn("[menu-bar] the menu bar item refused its menu", error);
		}
	};
	const sync = () => {
		if (over || pending) return;
		pending = true;
		defer(() => {
			pending = false;
			void send();
		});
	};

	const stops = [
		follow(sync),
		followHeld(sync),
		look.follow(sync),
		followLanguage(sync),
		disposableListener(
			onChosen((id) => {
				const target = targets[id];
				if (!target) return;
				open(target).catch((error) => {
					console.warn("[menu-bar] could not open what was chosen in the menu bar", error);
				});
			}),
		),
	];
	function stop() {
		if (over) return;
		over = true;
		for (const each of stops) each();
	}
	sync();
	return stop;
}

/** The row the person chose, in this window. */
async function openMenuBarTarget(target: MenuBarTarget): Promise<void> {
	const sidebar = useWindowSidebarStore.getState();
	switch (target.kind) {
		case "conversation":
			return openWorkRow(target);
		case "work":
			await bringWindowForward();
			sidebar.setTab("work");
			return;
		case "channels":
			await bringWindowForward();
			sidebar.setTab("channels");
			return;
		case "schedules":
			await bringWindowForward();
			showSchedules();
			return;
		case "settings":
			await bringWindowForward();
			runAppCommand({ command: "open-settings" });
			return;
		case "quickMessage":
			// Over the app in front, as the shortcut opens it: this window stays
			// where it is.
			return quickMessageShow();
		case "open":
			// The native side brought the window forward already.
			return;
	}
}

/** Work's rows as the menu shows them, and the counts beside them. */
function readMenuBarList(): MenuBarList {
	return {
		...readWorkListedRows(MENU_BAR_ROWS),
		// The badge's number, whatever its own switch says.
		count: waitingCount(),
		unreadChannels: useTeamUnread.getState().channels,
		schedules: [...useFailedStarts.getState().schedules.values()],
	};
}

const DARK = "(prefers-color-scheme: dark)";

/** The menus' look as this window reads it, and the screen's scale. */
const windowLook: MenuBarLook = {
	read: () => ({
		dark: globalThis.matchMedia?.(DARK).matches ?? false,
		pixelRatio: globalThis.devicePixelRatio || 1,
	}),
	follow(changed) {
		const scheme = globalThis.matchMedia?.(DARK);
		scheme?.addEventListener("change", changed);
		// A query for the scale now, asked again once it no longer holds.
		let scale: MediaQueryList | undefined;
		const rescaled = () => {
			watchScale();
			changed();
		};
		const watchScale = () => {
			scale?.removeEventListener("change", rescaled);
			scale = globalThis.matchMedia?.(`(resolution: ${globalThis.devicePixelRatio || 1}dppx)`);
			scale?.addEventListener("change", rescaled);
		};
		watchScale();
		return () => {
			scheme?.removeEventListener("change", changed);
			scale?.removeEventListener("change", rescaled);
		};
	},
};

/** The window's document carries the language its words are drawn in
 * (useAppLanguage): the menu follows it once that catalog is loaded. */
function followAppLanguage(changed: () => void): () => void {
	const told = () => {
		void ensureLangLoaded(currentLang()).then(changed, changed);
	};
	const observer = new MutationObserver(told);
	observer.observe(document.documentElement, { attributes: true, attributeFilter: ["lang"] });
	// The first model may be read before its language's catalog.
	told();
	return () => observer.disconnect();
}
