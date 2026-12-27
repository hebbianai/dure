import { t } from "@/lib/i18n";
import { type DesktopPlatform, detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

const KEYS: Record<DesktopPlatform, string> = {
	macos: "files.reveal.finder",
	windows: "files.reveal.explorer",
	linux: "files.reveal.folder",
	unknown: "files.reveal.folder",
};

/** The words for showing a file where it sits in the platform's file
 * manager: Finder on macOS, Explorer on Windows, its folder elsewhere. */
export function revealLabel(platform: DesktopPlatform = detectDesktopPlatform()): string {
	return t(KEYS[platform]);
}
