import { createRoot } from "react-dom/client";
import { AppsPage } from "@/components/settings/AppsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "setup";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const invoke = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "mail_connections") return {
		connections: scene.startsWith("setup") ? [] : [
			{ id: "a".repeat(32), name: "Work", address: "work@example.org", projectIds: ["studio"], needsSignIn: false, temporary: false, removing: false },
			{ id: "b".repeat(32), name: "Private", address: "private@example.org", projectIds: ["garden"], needsSignIn: true, temporary: false, removing: false },
		],
	};
	if (command === "dure_backend_route_assert") return route;
	if (command === "dure_backend_request" && args.operation === "projects.list") return {
		schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route,
		result: { schemaVersion: 1, complete: true, projects: [{ id: "studio", displayName: "Studio" }, { id: "garden", displayName: "Garden" }] },
	};
	return invoke(command, args);
};

const root = document.getElementById("root");
if (root) createRoot(root).render(
	<TooltipProvider>
		<div className="h-screen overflow-y-auto bg-background text-foreground" style={{ padding: 32 }}><AppsPage /></div>
	</TooltipProvider>,
);
if (scene === "disconnect" || scene === "grant") {
	const observer = new MutationObserver(() => {
		if (!root?.textContent?.includes("Studio")) return;
		const item = document.querySelector<HTMLElement>('[role="menuitem"]');
		const label = t(scene === "grant" ? "settings.mail.add" : "settings.mail.disconnect");
		const button = [...document.querySelectorAll("button")].find(it => it.textContent === label);
		if (item || (button && scene === "disconnect")) {
			observer.disconnect();
			(item ?? button)?.click();
		} else if (button && button.getAttribute("aria-expanded") === "false") {
			button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
		}
	});
	observer.observe(document.body, { childList: true, subtree: true, characterData: true });
}
