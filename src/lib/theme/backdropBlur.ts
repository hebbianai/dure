import { isTauri } from "@/lib/ipc/core";
import { webviewDrawsBackdropBlur } from "@/lib/ipc/system";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** Marks the page while its WebView draws no backdrop blur; index.css then
 * paints every surface that leans on the blur in its own colour alone. Only
 * WebKitGTK can be without it. The mark stands until the window answers, and
 * stays if it can't: a menu is then plain rather than unreadable. */
export async function markMissingBackdropBlur(): Promise<void> {
	if (!isTauri() || detectDesktopPlatform() !== "linux") return;
	const { dataset } = document.documentElement;
	dataset.backdropBlur = "none";
	if (await webviewDrawsBackdropBlur().catch(() => false)) {
		delete dataset.backdropBlur;
	}
}
