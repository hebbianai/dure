// Settings › Shortcuts › Quick message (#3098): the production row in each
// state, with the native side's state set to what the scene says. Nothing is
// held system-wide. Scenes: no key (`not-set`), recording one (`recording`),
// a key held (`held`), one another app holds (`taken`), a desktop session
// that lets no app hold one (`unsupported`), a key the native side refused
// (`invalid`), a key saved and not answered for yet (`pending`), and a key
// that also runs the app's own search (`conflict`).
import { createRoot } from "react-dom/client";
import { QuickMessageShortcutSetting } from "@/components/settings/QuickMessageShortcutSetting";
import { setLang } from "@/lib/i18n";
import type { QuickMessageShortcutState } from "@/lib/ipc/quickMessage";
import { useQuickMessageShortcutState } from "@/lib/quickMessage/quickMessageShortcut";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "not-set";
setLang("en");

// The app's search is ⌘P on macOS and Ctrl+P elsewhere.
const search = detectDesktopPlatform() === "macos" ? "Super+KeyP" : "Control+KeyP";
const K = "Control+Alt+KeyK";
/** The saved key, and what the native side says it holds. */
const scenes: Record<string, { saved: string | null; native: QuickMessageShortcutState }> = {
	"not-set": { saved: null, native: { accelerator: null, answer: "off" } },
	recording: { saved: null, native: { accelerator: null, answer: "off" } },
	held: { saved: K, native: { accelerator: K, answer: "registered" } },
	taken: { saved: K, native: { accelerator: K, answer: "taken" } },
	unsupported: { saved: K, native: { accelerator: K, answer: "unsupported" } },
	invalid: { saved: K, native: { accelerator: K, answer: "invalid" } },
	pending: { saved: K, native: { accelerator: null, answer: "off" } },
	conflict: { saved: search, native: { accelerator: search, answer: "registered" } },
};
const { saved, native } = scenes[scene] ?? scenes["not-set"];
useStore.setState({ quickMessageShortcut: saved, shortcutOverrides: {} });
useQuickMessageShortcutState.setState({ native, followed: true });

createRoot(document.getElementById("root") as HTMLElement).render(
	// The height is inline: Tailwind scans only src/, so a class no app file
	// uses (min-h-screen) is never generated, and the dark page showed the
	// body's ground below the row.
	<div className="bg-background px-8 text-foreground" style={{ minHeight: "100vh" }}>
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
