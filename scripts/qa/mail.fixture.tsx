import { createRoot } from "react-dom/client";
import { WorkReviewAsks } from "@/components/work/WorkAgentAsks";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { managedAgentFixture } from "@/test/agentFixtures";
import { useStore } from "@/store";
import { AppsPage } from "@/components/settings/AppsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import "@/index.css";

const view = new URLSearchParams(location.search).get("scene") ?? "setup";
const lang = view.endsWith("-ko") ? "ko" : "en";
const scene = view.replace(/-ko$/, "");
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const studio = { id: "studio", scopeId: "personal", rootId: "desk", repositoryId: "art" };
const garden = { id: "garden", scopeId: "personal", rootId: "home", repositoryId: "trees" };
const work = { id: "a".repeat(32), name: "Work", address: "work@example.org", projects: scene === "empty" ? [] : [studio], needsSignIn: false, temporary: false, removing: false, unsaved: scene === "recovery" };
const issuesHost = "mcp.example.com";
const tracker = { ...work, service: "issues", id: "c".repeat(32), name: "Orchard", address: "Orchard",
	projects: scene === "tracker" ? [] : [garden], needsSignIn: scene === "expired", renewalPending: scene === "renewal" };
const custom = { ...work, id: "d".repeat(32), service: "custom", name: "Library",
	address: "https://docs.example.org:8443/mcp", projects: [garden] };
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const invoke = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "mail_connections") return {
		issuesHost,
		connections: scene === "custom-granted" ? [work, custom] : scene.startsWith("custom-") ? [work] : scene === "setup" ? [] : scene === "connect" ? [work] :
			["tracker", "expired", "renewal"].includes(scene) ? [work, tracker] : [
			work,
			{ id: "b".repeat(32), name: "Private", address: "private@example.org", projects: scene === "empty" ? [] : [garden], needsSignIn: true, temporary: false, removing: scene === "empty" || scene === "recovery" },
		],
	};
	if (command === "custom_connect" && scene === "custom-refused") throw "custom_no_self_registration";
	if (command === "custom_connect" && scene === "custom-signin-host") return { issuesHost, connections: [work], confirmSignInHost: "id.other.example" };
	if (command === "mail_disconnect" && scene === "recovery") return { issuesHost, connections: [work], missingSignIn: true };
	if (command === "mail_projects") return {
		complete: true, projects: scene === "empty" ? [] : [{ project: studio, name: "Studio" }, { project: garden, name: "Garden" }],
	};
	return invoke(command, args);
};

const editor = managedAgentFixture({ name: "Editor", projectId: garden.id });
const write = scene.startsWith("write-");
if (write) {
	const status = scene === "write-allowed" ? "allowed" : scene === "write-denied" ? "denied"
		: scene === "write-withdrawn" ? "withdrawn"
		: scene === "write-reconnect" ? "reconnect" : scene === "write-refused" ? "refused"
		: scene === "write-uncertain" ? "uncertain" : "waiting";
	useStore.setState({ agents: [editor], projects: [{ id: garden.id, name: "Garden", path: "/garden", kind: "local", isRepo: true }] });
	useAgentAttention.setState({ appWrites: [{
		id: "f".repeat(32), agentId: editor.id, projectId: garden.id, sessionId: "session-1", workspaceId: "workspace-1",
		name: custom.name, address: custom.address,
		host: "docs.example.org:8443", tool: "add_comment", description: "Adds a comment to a page.",
		arguments: JSON.stringify({ page: "Spring plans", text: "Ready for review." }, null, 2),
		status, askedMs: Date.now(), repeat: scene === "write-repeat",
		answeredMs: status === "waiting" ? null : new Date().setHours(14, 5, 0, 0),
	}] });
}

const root = document.getElementById("root");
if (root) createRoot(root).render(
	<TooltipProvider>
		{write
			? <div className="@container/chat h-screen bg-background py-4 text-foreground"><WorkReviewAsks agent={editor} /></div>
			: <div className="h-screen overflow-y-auto bg-background text-foreground" style={{ padding: 32 }}><AppsPage /></div>}
	</TooltipProvider>,
);
if (scene === "disconnect" || scene === "grant" || scene === "recovery") {
	const observer = new MutationObserver(() => {
		if (!root?.textContent?.includes("Studio")) return;
		const item = document.querySelector<HTMLElement>('[role="menuitem"]');
		const label = t(scene === "grant" ? "settings.mail.add" : scene === "recovery" ? "settings.mail.finish" : "settings.mail.disconnect");
		const button = [...document.querySelectorAll("button")].find(it => it.textContent === label);
		if (item || (button && scene !== "grant")) {
			observer.disconnect();
			(item ?? button)?.click();
		} else if (button && button.getAttribute("aria-expanded") === "false") {
			button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
		}
	});
	observer.observe(document.body, { childList: true, subtree: true, characterData: true });
}

if (scene.startsWith("custom-")) {
	const observer = new MutationObserver(() => {
		const input = document.querySelector<HTMLInputElement>('input[type="url"]');
		const section = input?.closest("section");
		if (!input || !section) return;
		if (scene === "custom-granted") {
			if (!section.textContent?.includes("Garden")) return;
		} else if (!input.value) {
			Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, custom.address);
			input.dispatchEvent(new Event("input", { bubbles: true }));
			return;
		} else if ((scene === "custom-refused" && !section.querySelector('[role="status"], [role="alert"]')) || (scene === "custom-signin-host" && !section.querySelector('[role="alertdialog"]'))) {
			section.querySelector<HTMLButtonElement>("button:enabled")?.click();
			return;
		}
		observer.disconnect();
		section.scrollIntoView({ block: "center" });
	});
	observer.observe(document.body, { childList: true, subtree: true, characterData: true });
}
