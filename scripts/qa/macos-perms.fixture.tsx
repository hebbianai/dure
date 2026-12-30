// Settings › macOS permissions (#3914) and Local Network notice (#4060) over
// canned states. `?scene=` selects `<state>` or `<state>-ko`:
// `v26-not-allowed`, `v27-not-allowed`, `v273-not-allowed`, `v273-allowed`,
// `local-network-notice-ask`, `local-network-notice-blocked`.
import { createRoot } from "react-dom/client";
import { LocalNetworkNotice } from "@/components/settings/LocalNetworkNotice";
import { MacosPermsPage } from "@/components/settings/MacosPermsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { MacosPermissions } from "@/lib/ipc";
import type { LocalNetworkNoticeState } from "@/lib/settings/useLocalNetworkNotice";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "v273-not-allowed";
const scene = asked.replace(/-ko$/, "");
const lang = asked.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const base: MacosPermissions = {
	accessibility: false,
	screen_recording: true,
	full_disk: null,
	microphone: true,
	camera: null,
	bluetooth: null,
	app_bundle_path: "/Applications/Dure.app",
	app_version: "0.3.96",
	macos_version: "27.3.0",
};

const permsByScene: Record<string, MacosPermissions> = {
	"v26-not-allowed": { ...base, accessibility: false, macos_version: "26.5.0" },
	"v27-not-allowed": { ...base, accessibility: false, macos_version: "27.0.1" },
	"v273-not-allowed": { ...base, accessibility: false, macos_version: "27.3.0" },
	"v273-allowed": { ...base, accessibility: true, macos_version: "27.3.0" },
};

const currentPerms = permsByScene[scene] ?? permsByScene["v273-not-allowed"];
const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "macos_permissions") return currentPerms;
	return original(command, args);
};

const noticeByScene: Record<string, LocalNetworkNoticeState> = {
	"local-network-notice-ask": {
		step: "ask",
		busy: false,
		failed: false,
		onContinue: () => {},
		onNotNow: () => {},
		onOpenSettings: () => {},
		onClose: () => {},
	},
	"local-network-notice-blocked": {
		step: "blocked",
		busy: false,
		failed: false,
		onContinue: () => {},
		onNotNow: () => {},
		onOpenSettings: () => {},
		onClose: () => {},
	},
};

const noticeScene = noticeByScene[scene];
const root = document.getElementById("root");
if (root) {
	createRoot(root).render(
		<TooltipProvider>
			{noticeScene ? (
				<div className="relative h-screen w-screen bg-surface-terminal text-foreground">
					<LocalNetworkNotice notice={noticeScene} />
				</div>
			) : (
				<div className="h-screen overflow-y-auto bg-surface-terminal px-5 pt-4 pb-11 text-foreground sm:px-9">
					<div className="mx-auto flex max-w-2xl flex-col gap-6">
						<MacosPermsPage />
					</div>
				</div>
			)}
		</TooltipProvider>,
	);
}
