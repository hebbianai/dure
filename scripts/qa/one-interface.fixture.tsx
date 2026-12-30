// Production menus and their owners, with a read-only backend and invented data.
// Use ?scene=menu-ko&theme=dark or the one-interface ui:capture plan.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { EllipsisVertical } from "lucide-react";
import { AgentProjectMove } from "@/components/agents/AgentProjectMove";
import { AgentLaunchSelectionSurfaceControls, useAgentLaunchSelectionOwner } from "@/components/agents/AgentLaunchSelectionControls";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import { AgentPanelToolbarFrame } from "@/components/panels/AgentPanelToolbarFrame";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import { ActivityRail } from "@/components/sidebar/ActivityRail";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationTitle } from "@/components/work/WorkRowMenu";
import { PaneActionDropdown } from "@/components/workspace/PaneActionMenu";
import { buildPaneActionMenuSections } from "@/components/workspace/PaneActionMenuSections";
import { SidebarTitleBar, WorkspaceTitleBar } from "@/components/workspace/WindowTitleBar";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import { catalogSource, chatSession } from "./fixtures/toolbarChatSession";
import "@/index.css";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "toolbar-en";
const view = scene.replace(/-(en|ko)$/, "");
const lang = scene.endsWith("-ko") ? "ko" : "en";
const dark = query.has("theme") ? query.get("theme") === "dark" : matchMedia("(prefers-color-scheme: dark)").matches;
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
document.documentElement.classList.toggle("dark", dark);
const noop = () => {};
const agent = managedAgentFixture({ id: chatSession.draftIdentity.agentId, name: "Cedar", provider: "codex" });
const project = { id: agent.projectId, kind: "local" as const, name: "Cedar", path: "/work/cedar", isRepo: true };
const work = view === "work-goal-menu";
// Two border pixels leave 350 px for the chat container.
const narrow = view === "menu" || view === "narrow";
const menuId = work ? "work:" + agent.id : "cedar-pane";
const launch: AgentRuntimeLaunchSelectionView = {
  ownerKey: "cedar", model: "gpt-5.6-sol", effort: "high", permissionMode: "default", loaded: true,
  hydrationError: false, switching: false, error: null, retryHydration: noop, dismissError: noop,
  switchSelection: async () => ({ outcome: "applied" }),
};

function mockReads() {
  const bridge = (window as unknown as { __TAURI_INTERNALS__: {
    invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  } }).__TAURI_INTERNALS__;
  const original = bridge.invoke.bind(bridge);
  const route = testDureBackendRouteAuthority("qa-local", "generation-1", "local");
  bridge.invoke = async (command, args = {}) => {
    if (command === "dure_backend_route_assert") return route;
    if (command !== "dure_backend_request") return original(command, args);
    const result = (() => {
      switch (args.operation) {
        case "agent_runtime.keep_awake.get": return { agentId: agent.id, keepAwake: false };
        case "agent_runtime.follow_checks.get": return { agentId: agent.id, followChecks: false, canFollow: true };
        case "workspace_environment.invoke": return { proAvailable: true, environments: [{
          id: "env-" + "a".repeat(64), revision: 2, name: "Cedar", projectPath: project.path, recipeId: "lima",
          recipeName: "Lima", status: "suspended", error: null, createdAtMs: 1, updatedAtMs: 2, canSuspend: true,
          connection: { host: "127.0.0.1", port: 2222, user: "dure", keyPath: null, projectRoot: "/work/cedar" },
        }] };
      }
    })();
    if (!result) return original(command, args);
    return { schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation,
      routeAuthority: route, result: { schemaVersion: 1, ...result } };
  };
}

function Conversation() {
  const [open, setOpen] = useState(view.endsWith("menu"));
  const presentation = useAgentLaunchControlsPresentation(launch);
  const pills = useAgentLaunchSelectionOwner({
    provider: "codex", runtime: "terminal", launch, busy: false, catalog: codexModelCatalog, catalogSource,
  });
  const { launchSelection } = useChatLaunchSelectionOwner(chatSession, { agentId: agent.id, launch, catalogSource, busy: false });
  const sections = buildPaneActionMenuSections({
    agent, panelId: menuId, closePane: noop, conversionBusy: false, conversionTarget: "standalone",
    convertSession: noop, changePermissionMode: noop, copyTranscript: noop, delegateTask: noop,
    desktopId: "main", desktopKind: undefined, spaces: [{ id: "main", name: "Cedar" }, { id: "other", name: "Atlas" }],
    hide: noop, history: noop, newAgent: noop, openAgentRename: noop, openPaneInfo: noop, openPaneRename: noop,
    file: undefined, pinned: false, rehostAvailable: true, rehostBusy: false, recentSshHostId: undefined,
    rehostToCurrentBuild: noop, removableWorktree: true, splitPane: noop, splitSshPane: noop, splitTerminalPane: noop,
    sshHosts: [], switchCandidates: [], switchToAgent: noop, togglePin: noop, deleteAgent: noop,
    refreshConversation: noop, reviewConversation: noop,
    maximize: { label: t("workspace.pane.maximize"), maximized: false, toggle: noop, icon: null },
  });
  const trigger = <button type="button" className="ml-auto p-1"><EllipsisVertical size={16} /></button>;
  return (
    <section className="mx-auto flex h-full max-w-full flex-col border border-glass-hairline bg-surface-pane"
      style={{ width: narrow ? 352 : 780 }}>
      <header className="flex items-center border-b border-glass-hairline px-3 py-1 text-sm">
        {work ? <WorkConversationTitle name={agent.name} row={{
          key: "local\n" + agent.id, waits: false,
          agent: { app: agent, id: agent.id, profile: "local", managed: false, leads: false, needsPerson: false, session: "live" },
        }} /> : <>
          {agent.name}
          <PaneActionDropdown open={open} onOpenChange={setOpen} sections={sections}
            foldedHeader={new Set(narrow ? ["split", "narrow"] : [])} trigger={trigger} />
        </>}
      </header>
      {!work && <AgentProjectMove menuId={menuId} port={{ prepare: async () => { throw new Error("Read only"); } }} />}
      {view === "toolbar" ? (
        <>
          <AgentPanelToolbarFrame agent={agent} hmux presentFork={noop}>
            {pills && <AgentLaunchSelectionSurfaceControls surface={pills} busy={false} presentation={presentation} />}
          </AgentPanelToolbarFrame>
          <div className="flex-1 bg-surface-terminal" />
        </>
      ) : (
        <div className="@container/chat flex min-h-0 flex-1 flex-col justify-end">
          <AgentGoalBar session={chatSession} menuId={menuId} />
          <ChatComposer session={chatSession} disabled={false} launchSelection={launchSelection} />
        </div>
      )}
    </section>
  );
}

async function find(selector: string, prefix = "") {
  for (let tries = 0; tries < 160; tries++) {
    const element = [...document.querySelectorAll<HTMLElement>(selector)].find(
      (el) => !el.matches(":disabled") && el.textContent?.trim().startsWith(prefix));
    if (element) return element;
    await new Promise((resolve) => setTimeout(resolve, 40));
  }
  throw new Error("Missing " + selector + " " + prefix);
}
async function enter(selector: string, prefix?: string) {
  const element = await find(selector, prefix);
  element.focus();
  element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
}
async function show() {
  if (["new", "other", "windows"].includes(view)) {
    if (view === "windows") setDesktopPlatform("windows");
    await import("./work-new.fixture");
    useStore.setState({ installedAgents: ["codex", "gemini", "goose", "antigravity"] });
    await enter('[aria-label="' + t("work.new.runSettings") + '"]');
    await enter('[role="menuitem"]', t("common.provider"));
    if (view === "other") await enter('[role="menuitem"]', t("work.new.otherAgents"));
    await find('[role="menuitem"]', t("work.new.otherAgents"));
    return;
  }
  if (view === "schedule") {
    await import("./schedule-workspace.fixture");
    (await find("button", "Atlas")).click();
    return;
  }
  mockReads();
  useBackendCompatibilityStore.setState({ localBackend: { kind: "current", profileId: "local", remote: null, version: "0.3.111" } });
  useStore.setState({ agents: [agent], projects: [project], language: lang });
  if (view === "general") useStore.getState().setUiPrefs({ hiddenToolbarControls: ["launch-effort"] });
  if (view === "goal" && chatSession.page) chatSession.page.goal = {
    schemaVersion: 1, agentId: agent.id, revision: 1, status: "active", detail: null,
    objective: lang === "ko" ? "캐시 갱신이 느린 이유를 찾으세요." : "Find out why the cache refresh is slow.",
    activationCursor: { epoch: "fixture", sequence: 0 }, createdAtMs: 1, updatedAtMs: 1,
  };
  const page = view === "environment" ? "environments"
    : view === "terminal" || view === "appearance" || view === "general" ? view : undefined;
  createRoot(document.getElementById("root")!).render(
    <TooltipProvider>
      <main className="h-screen bg-background text-foreground">
        {page ? <SettingsDialog initialPage={page} onClose={noop} />
          : view === "more" ? <div className="flex h-full"><ActivityRail onOpenSettings={noop} /></div>
          : view === "title" ? (
            <div className="flex border-b border-glass-hairline bg-sidebar">
              <SidebarTitleBar />
              {/* The capture server runs in development. Omit its developer-only Pinpoint button. */}
              {import.meta.env.DEV && <style>{'button:has(.lucide-crosshair) { display: none; }'}</style>}
              <div className="grow">
                <WorkspaceTitleBar />
              </div>
            </div>
          ) : <Conversation />}
      </main>
    </TooltipProvider>,
  );
  if (work) await enter("h1 button");
  if (view === "more") await enter('[aria-label="' + t("sidebar.rail.more") + '"]');
  if (page) {
    const label = {
      terminal: t("settings.terminal.finalResponseOnly.title"), appearance: t("settings.appearance.resourceMonitor.title"),
      general: t("settings.general.hiddenControls.title"), environments: t("environments.resume"),
    }[page];
    (await find('[data-setting="' + label + '"]')).scrollIntoView({ block: "center" });
  }
}
await show();
document.documentElement.dataset.ready = "true";
