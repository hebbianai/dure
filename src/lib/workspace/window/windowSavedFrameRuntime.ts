import { availableMonitors, getCurrentWindow } from "@tauri-apps/api/window";
import { browserLocalStorage } from "@/lib/persistence/windowPresentationStorage";
import { disposableListener } from "@/lib/platform/disposableListener";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { subscribeCurrentWindowResize } from "@/lib/workspace/window/currentWindowResize";
import {
	rememberWindowFrame,
	savedWindowFrame,
	windowFrameOptions,
} from "@/lib/workspace/window/windowSavedFrame";

/** How long after the last move or resize a window's frame is saved. */
const SAVE_DELAY_MS = 400;

/** Creation options that put the window with this label back as it was left;
 *  none when nothing was saved for it. */
export async function savedWindowFrameOptions(label: string) {
	const saved = savedWindowFrame(browserLocalStorage(), label);
	if (!saved) return {};
	const monitors = await availableMonitors().catch(() => []);
	// Windows lays its displays out in physical pixels; macOS and Linux lay
	// them out in logical ones (src-tauri quick_message/placement.rs).
	const platform = detectDesktopPlatform();
	return windowFrameOptions(saved, monitors, {
		sharedLogicalSpace: platform === "macos" || platform === "linux",
	});
}

/** Saves this window's size and place a moment after each move or resize, and
 *  once it has opened when nothing is saved for it. Returns what stops it. */
export function startSavingWindowFrame(): () => void {
	const win = getCurrentWindow();
	let timer: ReturnType<typeof setTimeout> | undefined;
	let newest = 0;
	let stopped = false;
	const save = async () => {
		newest += 1;
		const turn = newest;
		const [position, size, scaleFactor, maximized, fullscreen, minimized] =
			await Promise.all([
				win.outerPosition(),
				win.innerSize(),
				win.scaleFactor(),
				win.isMaximized(),
				win.isFullscreen(),
				win.isMinimized(),
			]);
		// A save that began later reads the window later.
		if (stopped || turn !== newest) return;
		await rememberWindowFrame(browserLocalStorage(), win.label, {
			position,
			size,
			scaleFactor,
			maximized,
			fullscreen,
			minimized,
		});
	};
	const saveSoon = () => {
		if (stopped) return;
		clearTimeout(timer);
		timer = setTimeout(() => {
			void save().catch((error) =>
				console.warn("[window] size and place were not saved", error),
			);
		}, SAVE_DELAY_MS);
	};
	const stopResize = subscribeCurrentWindowResize(saveSoon);
	const stopMove = disposableListener(win.onMoved(saveSoon));
	// A window that came back keeps what the person left until they move or
	// resize it: its display may be away for now.
	if (!savedWindowFrame(browserLocalStorage(), win.label)) saveSoon();
	return () => {
		stopped = true;
		clearTimeout(timer);
		stopResize();
		stopMove();
	};
}
