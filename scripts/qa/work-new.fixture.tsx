// Production Work components over read-only backend fixtures. No provider starts.
import { createRoot } from "react-dom/client";
import { WorkMain } from "@/components/work/WorkMain";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { useStore } from "@/store";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { setLang, t } from "@/lib/i18n";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "project";
const provider = new URLSearchParams(location.search).get("provider") === "claude" || scene === "failed" ? "claude" : "codex";
const accountId = provider + "-personal";
const narrow = scene === "narrow" || scene.endsWith("-narrow");
const waits = scene.startsWith("waits");
if (scene === "cloud") setLang("en");
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
const answer = (result: unknown) => ({ schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route, result });
bridge.invoke = async (command, args = {}) => {
  if (command === "dure_backend_route_assert") return route;
  if (command === "local_repository_status") return { status: "repository" };
  if (command === "dure_backend_request") {
    if (args.operation === "agent_spawn.suggest_name") return answer({ schemaVersion: 1, name: "Review the cache and explain why the refresh is slow." });
    if (args.operation === "agent_spawn.start" && scene === "failed") return answer({ schemaVersion: 1, receipt: {
      schemaVersion: 1, operationId: "start-1", state: "retry_required", terminalCode: null,
      recovery: { kind: "retry_required", stage: "structured_launch", error_code: "claude_conversation_host_attach_failed", error_detail: "host_exited_before_ready: capability_boundary_mismatch" },
      plan: { agentId: "agent-1", request: { agentName: "review-the-cache" }, authority: { backendId: route.backend.id, backendGeneration: route.backend.generation } },
    } });
    if (args.operation === "agent_spawn.start") throw new Error("Capture never starts an agent");
    if (args.operation === "provider_recovery.get") return answer({ schemaVersion: 1, providerId: provider, policy: null,
      profiles: [{ schemaVersion: 1, providerId: provider, referenceId: accountId, credentialGeneration: "credential-1" }],
      logins: [{ credentialGeneration: "credential-1", signedIn: true, usage: { capturedAtMs: Date.now(), fiveHour: { usedPercent: 12, resetsAtMs: Date.now() + 3600000 }, weekly: { usedPercent: scene === "limit" ? 100 : 42, resetsAtMs: Date.now() + 86400000 } } }],
    });
    if (args.operation === "agent_spawn.cloud_environments") return answer({ schemaVersion: 1, environments: [
      { id: "qa~asenvcfg_cedar", project: "cedar", at: Date.UTC(2026, 11, 18) },
      { id: "qa~asenvcfg_grove", project: "grove", at: Date.UTC(2026, 11, 15) },
    ], catalog: [
      { id: "qa~asenvcfg_cedar", name: "Cedar frontend", shared: false },
      { id: "qa~asenvcfg_grove", name: "Grove", shared: false },
      { id: "qa~asenvcfg_checks", name: "Linux checks", shared: true },
    ], lastUsed: "qa~asenvcfg_cedar" });
    if (args.operation === "provider_catalog.read") return answer({ schemaVersion: 1, models: [] });
  }
  return original(command, args);
};
const project = { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local" as const, isRepo: true };
useStore.setState((state) => ({ projects: scene === "empty" ? [] : [project], agents: [], sshHosts: scene === "cloud"
    ? [{ id: "lab", name: "Lab server", host: "lab.example.org", port: 22, user: "qa", auth: "auto" }] : [],
  accounts: [{ id: accountId, name: "Personal", provider, dir: `/qa/accounts/${accountId}` }],
  installedAgents: [provider], activeAccounts: { [provider]: accountId },
  uiPrefs: { ...state.uiPrefs, defaultProvider: provider },
}));
useWorkNewStore.setState({ open: true, folderWaits: waits, choices: { projectId: scene === "empty" ? null : project.id, hostId: null,
  provider, accountId: scene === "failed" ? null : accountId, model: null, effort: null, permission: "inherit", name: null, reportsTo: null,
} });
useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ sending: waits, body: scene === "empty" ? "" : "Review the cache and explain why the refresh is slow." }));
createRoot(document.getElementById("root")!).render(
  <div className="flex h-screen bg-background text-foreground" style={narrow ? { width: 440, margin: "auto" } : undefined}>
    {!narrow && <WorkConversationList className="w-60 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />}
    <main className="relative min-w-0 flex-1"><WorkMain /></main>
  </div>,
);
if (scene === "failed") {
  // Sends the note once, then opens the details of the failure.
  let sent = false;
  const step = () => {
    const form = document.querySelector("form");
    const view = document.querySelector<HTMLButtonElement>(`button[aria-label="${t("common.viewErrorDetails")}"]`);
    if (view) return view.click();
    if (form && !sent) { sent = true; form.requestSubmit(); }
    setTimeout(step, 100);
  };
  setTimeout(step, 500);
}
if (scene === "name" || scene === "name-narrow") {
  // Opens the name's edit box once the backend's title for the task is there.
  const step = () => {
    const box = document.querySelector<HTMLInputElement>(`input[aria-label="${t("work.new.name")}"]`);
    const preview = [...document.querySelectorAll("button")].find((button) => button.textContent === t("work.new.namedAfterTask"));
    if (box) return;
    preview?.click();
    setTimeout(step, 100);
  };
  setTimeout(step, 500);
}
if (scene === "menu") {
  const show = () => {
    const button = document.querySelector<HTMLButtonElement>(`button[aria-label="${t("work.new.runSettings")}"]`);
    if (button) button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    else requestAnimationFrame(show);
  };
  requestAnimationFrame(show);
}
