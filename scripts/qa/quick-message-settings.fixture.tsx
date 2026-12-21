// Settings › Shortcuts › Quick message (#3098): the production row in each
// state, with a stand-in for the native side that answers what the scene
// says. Nothing is held system-wide. Scenes: no key (`not-set`), recording
// one (`recording`), a key held (`held`), one another app holds (`taken`), a
// desktop session that lets no app hold one (`unsupported`), and a key that
// also runs the app's own search (`conflict`).
import { createRoot } from "react-dom/client";
import { QuickMessageShortcutSetting } from "@/components/settings/QuickMessageShortcutSetting";
import { setLang } from "@/lib/i18n";
import type { QuickMessageShortcutState } from "@/lib/ipc/quickMessage";
import { applyQuickMessageShortcut } from "@/lib/quickMessage/quickMessageShortcut";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "not-set";
setLang("en");

// The app's search is ⌘P on macOS and Ctrl+P elsewhere.
const search = detectDesktopPlatform() === "macos" ? "Super+KeyP" : "Control+KeyP";
const scenes: Record<string, { accelerator: string | null; answer: QuickMessageShortcutState }> = {
	"not-set": { accelerator: null, answer: "off" },
	recording: { accelerator: null, answer: "off" },
	held: { accelerator: "Control+Alt+KeyK", answer: "registered" },
	taken: { accelerator: "Control+Alt+KeyK", answer: "taken" },
	unsupported: { accelerator: "Control+Alt+KeyK", answer: "unsupported" },
	conflict: { accelerator: search, answer: "registered" },
};
const { accelerator, answer } = scenes[scene] ?? scenes["not-set"];
useStore.setState({ quickMessageShortcut: accelerator, shortcutOverrides: {} });
void applyQuickMessageShortcut(accelerator, { available: () => true, set: async () => answer });

createRoot(document.getElementById("root") as HTMLElement).render(
	<div className="min-h-screen bg-background px-8 text-foreground">
		<QuickMessageShortcutSetting />
	</div>,
);

if (scene === "recording") {
	// As the person presses the recorder.
	const record = () => {
		const button = document.querySelector<HTMLButtonElement>("[data-setting] button");
		if (button) button.click();
		else requestAnimationFrame(record);
	};
	requestAnimationFrame(record);
}
