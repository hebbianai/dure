import { getCurrentWindow } from "@tauri-apps/api/window";

type ForwardWindow = Pick<
	ReturnType<typeof getCurrentWindow>,
	"show" | "unminimize" | "setFocus"
>;

/** Brings a window forward (this one unless named), as a click on an alert
 * asks: shown, unminimized and focused, each step tried even when one
 * before it failed. */
export async function bringWindowForward(
	window: ForwardWindow = getCurrentWindow(),
): Promise<void> {
	await window.show().catch(() => {});
	await window.unminimize().catch(() => {});
	await window.setFocus().catch(() => {});
}
