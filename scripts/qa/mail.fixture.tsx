import { createRoot } from "react-dom/client";
import { WorkAppRequests, WorkAppRequestColumn } from "@/components/work/WorkAppRequests";
import { WorkListHead } from "@/components/work/WorkListHead";
import { WorkReviewAsks } from "@/components/work/WorkAgentAsks";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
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
const target = { source: "ssh" as const, hostId: "server-one", remote: { host: "cedar.example", port: 22, user: "sprout" } };
useStore.setState({ sshHosts: [{ ...target.remote, name: "Cedar", id: "tree", auth: "auto" }] });
const cedar = { ...garden, remote: { target, key: "1".repeat(64), name: "Garden", server: "server-one", user: "sprout", used: { agent: "Robin", at: Date.now() } } };
const serverProjects = scene === "server-key-changed"
	? [{ ...cedar, remote: { ...cedar.remote, key: "2".repeat(64), keyChanged: true } }]
	: scene === "server-used" ? [cedar] : [];
const onCedar = scene.includes("server");
const work = { id: "a".repeat(32), name: "Work", address: "work@example.org", projects: scene === "empty" ? [] : [studio], needsSignIn: false, temporary: false, removing: false, unsaved: scene === "recovery" };
const issuesHost = "mcp.example.com";
const tracker = { ...work, service: "issues", id: "c".repeat(32), name: "Orchard", address: "Orchard",
	projects: scene === "tracker" ? [] : [garden], needsSignIn: scene === "expired", renewalPending: scene === "renewal" };
const custom = { ...work, id: "d".repeat(32), service: "custom", name: "Library",
	address: "https://docs.example.org:8443/mcp", projects: [garden] };
const rule = { id: "e".repeat(32), project: garden, tool: "add_comment" };
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const invoke = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "mail_connections") return {
		issuesHost,
		connections: onCedar ? [{ ...custom, projects: [studio], serverProjects }] : scene === "custom-rule" ? [work, { ...custom, rules: [rule] }] :
			scene === "custom-granted" ? [work, custom] : scene.startsWith("custom-") ? [work] : scene === "setup" ? [] : scene === "connect" ? [work] :
			["tracker", "expired", "renewal"].includes(scene) ? [work, tracker] : [
			work,
			{ id: "b".repeat(32), name: "Private", address: "private@example.org", projects: scene === "empty" ? [] : [garden], needsSignIn: true, temporary: false, removing: scene === "empty" || scene === "recovery" },
		],
	};
	if (command === "mail_remove_rule" && args.id === custom.id && args.ruleId === rule.id) return { issuesHost, connections: [work, custom] };
	if (command === "custom_connect" && scene === "custom-refused") throw "custom_no_self_registration";
	if (command === "custom_connect" && scene === "custom-signin-host") return { issuesHost, connections: [work], confirmSignInHost: "id.other.example" };
	if (command === "mail_disconnect" && scene === "recovery") return { issuesHost, connections: [work], missingSignIn: true };
	if (command === "mail_projects") return {
		complete: true, projects: onCedar ? [{ project: studio, name: "Studio" }, { project: cedar, name: "Garden" }] : scene === "empty" ? [] : [{ project: studio, name: "Studio" }, { project: garden, name: "Garden" }],
	};
	return invoke(command, args);
};

const editor = managedAgentFixture({ name: onCedar ? "Robin" : "Editor", projectId: garden.id,
	...(onCedar && { runtimeBinding: managedBindingFixture({ backendProfileId: "Cedar" }) }) });
const automatic = scene.startsWith("write-automatic");
const write = scene.startsWith("write-");
if (write) {
	const status = ["write-allowed", "write-saved", "write-unsaved", "write-automatic"].includes(scene) ? "allowed" : scene === "write-denied" ? "denied"
		: scene === "write-withdrawn" ? "withdrawn"
		: scene === "write-reconnect" ? "reconnect" : scene.endsWith("-refused") ? "refused"
		: scene.endsWith("-disconnected") ? "disconnected" : scene.endsWith("-uncertain") ? "uncertain" : "waiting";
	useStore.setState({ agents: [editor], projects: [{ id: garden.id, name: "Garden", path: "/garden", kind: "local", isRepo: true }] });
	useAgentAttention.setState({ appWrites: [{
		id: "f".repeat(32), agentId: editor.id, projectId: garden.id, sessionId: "session-1", workspaceId: "workspace-1",
		...(onCedar && { remote: { profile: "server-one", profiles: ["server-one", "Cedar"], target, server: "server-one", agent: "Robin", project: "Garden" } }),
		name: custom.name, address: custom.address,
		host: "docs.example.org:8443", tool: rule.tool, description: "Adds a comment to a page.",
		arguments: JSON.stringify({ page: "Spring plans", text: "Ready for review." }, null, 2),
		status, askedMs: Date.now(), repeat: scene === "write-repeat",
		destructive: scene !== "write-tool-changed", toolChanged: scene === "write-tool-changed",
		ruleId: automatic ? rule.id : null,
		saved: scene === "write-saved" ? true : scene === "write-unsaved" ? false : null,
		answeredMs: status === "waiting" ? null : new Date().setHours(14, 5, 0, 0),
	}] });
}

const root = document.getElementById("root");
if (root) createRoot(root).render(
	<TooltipProvider>
		{scene.startsWith("write-server-list")
			? <div className="flex h-screen bg-background text-foreground">
				<div className="flex w-56 shrink-0 flex-col border-r bg-sidebar"><WorkListHead /><WorkAppRequests /></div>
				{scene.endsWith("-open") && <WorkAppRequestColumn />}
			</div>
			: write
			? <div className="@container/chat h-screen bg-background py-4 text-foreground"><WorkReviewAsks agent={editor} /></div>
			: <div className="h-screen overflow-y-auto bg-background text-foreground" style={{ padding: 32 }}><AppsPage targetRule={scene === "custom-rule" ? rule.id : undefined} /></div>}
	</TooltipProvider>,
);
if (scene === "write-server-list-open") {
	const observer = new MutationObserver(() => {
		const entry = [...document.querySelectorAll("button")].find(button => button.textContent?.includes(t("work.appWrite.requests")));
		if (!entry) return;
		observer.disconnect();
		entry.click();
	});
	observer.observe(document.body, { childList: true, subtree: true });
}
if (onCedar && !write) {
	const observer = new MutationObserver(() => {
		const row = document.querySelector('section[aria-label="Library"]');
		if (!row || (scene === "server-grant" ? !row.querySelector('[role="alertdialog"]') : !row.textContent?.includes("Robin"))) return;
		observer.disconnect();
		row.scrollIntoView({ block: "center" });
	});
	observer.observe(document.body, { childList: true, subtree: true, characterData: true });
}
if (automatic) {
	const observer = new MutationObserver(() => {
		const summary = document.querySelector("summary");
		if (!summary) return;
		observer.disconnect();
		summary.click();
	});
	observer.observe(document.body, { childList: true, subtree: true });
}
const grant = scene === "grant" || scene === "server-grant";
if (scene === "disconnect" || grant || scene === "recovery") {
	const observer = new MutationObserver(() => {
		if (!root?.textContent?.includes("Studio")) return;
		const item = document.querySelector<HTMLElement>('[role="menuitem"]');
		const label = t(grant ? "settings.mail.add" : scene === "recovery" ? "settings.mail.finish" : "settings.mail.disconnect");
		const button = [...document.querySelectorAll("button")].find(it => it.textContent === label);
		if (item || (button && !grant)) {
			observer.disconnect();
			(item ?? button)?.click();
		} else if (button && button.getAttribute("aria-expanded") === "false") {
			button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
		}
	});
	observer.observe(document.body, { childList: true, subtree: true, characterData: true });
}

if (scene.startsWith("custom-") && scene !== "custom-rule") {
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
