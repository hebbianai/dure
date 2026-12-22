// ipc/menuBar — the menu bar item on macOS, the tray icon on Windows and
// Linux (#3098). The window that keeps it hands the native side all it shows,
// pictures included; the native side draws the menu and says which row was
// chosen. Quit is the native side's own: it asks as the app's Quit does and
// never sends that row back.
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

/** A picture as RGBA8 rows, top row first, base64 in the standard alphabet. */
export interface MenuBarPixels {
	width: number;
	height: number;
	rgba: string;
}

/** RGBA8 bytes as `MenuBarPixels.rgba`. */
export function menuBarRgba(bytes: Uint8ClampedArray | Uint8Array): string {
	let binary = "";
	// In slices: one call with every byte as an argument overflows the stack.
	for (let at = 0; at < bytes.length; at += 0x8000) {
		binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
	}
	return btoa(binary);
}

export type MenuBarRow =
	| {
			kind: "item";
			/** Opaque to the native side, except `quit`. */
			id: string;
			text: string;
			/** A key into the model's pictures. */
			picture?: string;
			enabled?: boolean;
			/** A shortcut the system shows beside the text, as accelerator text
			 * ("Control+Alt+KeyK"); one it can't read is left out. */
			accelerator?: string;
			/** Whether choosing the row brings the window that hears the choice
			 * forward first. Unset: it does; `false`: the window stays where it
			 * is. */
			reveal?: boolean;
	  }
	| { kind: "separator" };

export interface MenuBarNativeModel {
	/** A key into `pictures`. */
	icon: string;
	/** Drawn in the menu bar's own colour from the icon's alpha (macOS). */
	iconTemplate: boolean;
	/** Beside the icon, where the platform draws text there (macOS). */
	title: string | null;
	tooltip: string;
	items: MenuBarRow[];
	/** Every picture the icon and the rows name, each time. */
	pictures: Record<string, MenuBarPixels>;
}

/** The row the native side quits through; it never comes back as chosen. */
export const MENU_BAR_QUIT_ID = "quit";

/** Shows the model. `unavailable`: this platform or session has no place for
 * it, now or later. Rejects with a string when the model is malformed. */
export const menuBarShow = (model: MenuBarNativeModel) =>
	invoke<"shown" | "unavailable">("menu_bar_show", { model });

/** Calls `chosen` with each row the person picks in the menu, until the
 * returned promise's function is called. Only this window hears it: the
 * native side tells the window that showed the model. */
export function onMenuBarChosen(chosen: (id: string) => void): Promise<() => void> {
	return getCurrentWebviewWindow().listen<{ id?: unknown }>("menu-bar:chosen", (event) => {
		const id = event.payload?.id;
		if (typeof id === "string") chosen(id);
	});
}
