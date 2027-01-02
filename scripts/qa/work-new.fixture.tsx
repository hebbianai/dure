// Production Work components over read-only backend fixtures. No provider starts.
import { createRoot } from "react-dom/client";
import { LaunchPermissions } from "@/components/settings/AgentLaunchPreferences";
import { WorkMain } from "@/components/work/WorkMain";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { useStore } from "@/store";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT, type NewAgentCheckout } from "@/lib/work/newAgentDraft";
import { DefaultProvider } from "@/components/settings/AgentLaunchPreferences";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { OPEN_MIN_WIDTH_PX } from "@/lib/work/openConversations";
import { withCheckout } from "@/lib/work/newAgentCheckout";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentFixture } from "@/test/agentFixtures";
import { cloudStartRefused } from "@/qa/cloudStartRefused";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "project";
const serverScene = scene.startsWith("server-");
const permissions = scene.startsWith("permissions-");
const settings = scene.startsWith("settings-");
const provider = scene === "permissions-goose" ? "goose"
  : scene === "permissions-oh-my-pi" ? "oh-my-pi"
  : scene === "permissions-claude" || new URLSearchParams(location.search).get("provider") === "claude" || scene === "failed" || serverScene ? "claude" : "codex";
const accountId = provider + "-personal";
const narrow = scene === "narrow" || /-narrow(-[a-z]{2})?$/.test(scene);
const checkTask = scene === "cloud-one" || scene.startsWith("cloud-five");
const examples = [
  ["home_path", "Review /home/lunarbird/src."],
  ["email", "Contact bird@example.com."],
  ["login", "Use Moonlight."],
  ["private_host", "Check bird.lan."],
  ["home_path", "Compare /home/lunarbird/docs."],
].slice(0, scene === "cloud-one" ? 1 : 5);
const worktreeCount = scene.includes("many") ? 60 : scene === "places-none" ? 0 : 3;
const automatic = scene.startsWith("auto-");
const savedCloud = scene.startsWith("auto-repository");
const older = scene.startsWith("auto-older");
const untouched = scene.startsWith("auto-repository-default") || older;
const setupOpen = scene.startsWith("auto-setup");
const moved = scene.startsWith("auto-moved");
const waits = scene.startsWith("waits");
const language = (["es", "fr", "ja", "ko", "pt", "zh"] as const).find((lang) => scene.endsWith("-" + lang)) ?? "en";
await ensureLangLoaded(language);
setLang(language);
document.documentElement.lang = language;
const task = (index: number) => ["cache-refresh", "login-loop", "release-notes"][index] ?? `review-task-${index + 1}`;
const worktrees = Array.from({ length: worktreeCount }, (_, index) => ({
  path: `/work/cedar/.worktrees/${task(index)}`, branch: `agent/${task(index)}`, isMain: false,
}));
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const route = serverScene
  ? testDureBackendRouteAuthority("qa-remote-backend", "qa-remote-gen", "build-box")
  : testDureBackendRouteAuthority("qa-backend", "qa-generation");
const refusal = scene.startsWith("cloud-refused") ? cloudStartRefused(scene.includes("long"), route.backend) : undefined;
const answer = (result: unknown) => ({ schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route, result });
bridge.invoke = async (command, args = {}) => {
  if (command === "dure_backend_profiles" && serverScene) {
    return { schemaVersion: 1, profiles: [testDureBackendProfile("build-box", "ssh")] };
  }
  if (command === "dure_backend_profiles" && older) {
    await new Promise<void>((done) => document.addEventListener("submit", () => setTimeout(done, 0), { once: true }));
    return { schemaVersion: 1, profiles: [testDureBackendProfile("local", "local")] };
  }
  if (command === "dure_backend_profiles" && automatic) return { schemaVersion: 1, profiles: [testDureBackendProfile("local", "local", { offersProviderChoice: true })] };
  if (command === "dure_backend_route_assert") return route;
  if (command === "local_repository_status" || command === "ssh_repository_status") return { status: "repository" };
  if (command === "scan_worktrees") return [{ path: "/work/cedar", branch: "main", isMain: true }, ...worktrees];
  if (command === "list_branches") return ["main", "release/2", ...worktrees.map(({ branch }) => branch)].map((name) => ({ name }));
  if (command === "dure_backend_request") {
    if (args.operation === "provider_launch_defaults.get" && serverScene) {
      const defaults = scene === "server-default-bypass"
        ? { claude: { permissionMode: "bypass_approvals" } }
        : {};
      return answer({ schemaVersion: 1, document: {
        schemaVersion: 1, revision: Object.keys(defaults).length, defaults, fingerprint: `sha256:${"a".repeat(64)}`,
      } });
    }
    if (args.operation === "agent_spawn.suggest_provider" && automatic) {
      if (scene.startsWith("auto-checking")) return new Promise(() => {});
      if (scene.startsWith("auto-timeout")) {
        throw { code: "backend_request_deadline_exceeded", message: "Suggestion timed out" };
      }
      const resetsAtMs = Date.now() + 3_600_000;
      const full = scene.startsWith("auto-full");
      if (full || setupOpen || scene.startsWith("auto-refused")) {
        const logins = ["Personal", "Work", "Projects"].map((accountName, index) => ({
          providerId: index === 0 ? "claude" : setupOpen && index === 2 ? "antigravity" : "codex", accountName,
          executionProfile: { kind: "credential_reference", reference_id: "qa-" + index, credential_generation: "qa-generation" },
          ...(full || index === 0 ? { reason: "limit", limit: { window: "weekly", resetsAtMs: resetsAtMs + index * 3_600_000 } }
            : { reason: index === 1 ? "unknown" : setupOpen ? "first_setup_open" : "paid" }),
        }));
        throw { code: "agent_spawn_no_provider_room", message: "No available login", details: { disposition: "terminal", logins, nextRoomAtMs: resetsAtMs } };
      }
      return answer({ schemaVersion: 1, providerId: provider, executionProfile: { kind: "provider_default" },
        providerNotice: { reason: "room", leftPercent: 77, window: "weekly", accountName: "Work", resetsAtMs } });
    }
    if (args.operation === "agent_spawn.suggest_name") return answer({ schemaVersion: 1, name: "Review the cache and explain why the refresh is slow." });
    if (checkTask && args.operation === "agent_spawn.choose_place") {
      const findings = examples.map(([kind], index) => ({ kind, line: index + 1 }));
      throw { code: "cloud_task_private", details: { disposition: "terminal", findings } };
    }
    if (refusal && args.operation === "agent_spawn.start") return answer(refusal.start);
    if (refusal && args.operation === "agent_spawn.choose_place") return answer(refusal.place);
    if (args.operation === "agent_spawn.start" && (args.body as { prepareOnly?: boolean })?.prepareOnly) {
      if (scene.startsWith("auto-wait")) return new Promise(() => {});
      if (scene.startsWith("auto-incomplete")) {
        throw { code: "agent_spawn_provider_checking", message: "Checking", details: { disposition: "retry_same" } };
      }
    }
    if (args.operation === "agent_spawn.start" && scene === "failed") return answer({ schemaVersion: 1, receipt: {
      schemaVersion: 1, operationId: "start-1", state: "retry_required", terminalCode: null,
      recovery: { kind: "retry_required", stage: "structured_launch", error_code: "claude_conversation_host_attach_failed", error_detail: "host_exited_before_ready: capability_boundary_mismatch" },
      plan: { agentId: "agent-1", request: { agentName: "review-the-cache" }, authority: { backendId: route.backend.id, backendGeneration: route.backend.generation } },
    } });
    if (args.operation === "agent_spawn.start") throw new Error("Capture never starts an agent");
    if (setupOpen && args.operation === "provider_recovery.get" && (args.body as { providerId?: string })?.providerId === "antigravity") {
      return answer({ schemaVersion: 1, providerId: "antigravity", policy: null,
        profiles: [{ schemaVersion: 1, providerId: "antigravity", referenceId: "qa-2", credentialGeneration: "qa-generation" }],
      });
    }
    if (args.operation === "provider_recovery.get") return answer({ schemaVersion: 1, providerId: provider, policy: null,
      profiles: [{ schemaVersion: 1, providerId: provider, referenceId: accountId, credentialGeneration: "credential-1" }],
      logins: [{ credentialGeneration: "credential-1", signedIn: true, usage: { capturedAtMs: Date.now(), fiveHour: { usedPercent: 12, resetsAtMs: Date.now() + 3600000 }, weekly: { usedPercent: scene === "limit" ? 100 : 42, resetsAtMs: Date.now() + 86400000 } } }],
    });
    if (args.operation === "agent_spawn.cloud_choice" && (savedCloud || scene.startsWith("always"))) return answer({ schemaVersion: 1,
      repository: "sample/repository-with-a-long-name", clouds: savedCloud ? ["codex"] : scene.startsWith("always-on") ? ["codex", "claude"] : [] });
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
  if (command === "app_caps" && (savedCloud || scene.startsWith("always"))) {
    const capabilities = await original(command, args) as { features: string[] };
    return { ...capabilities, features: [...capabilities.features, "cloud-use.allowed-v1"] };
  }
  return original(command, args);
};
const project = serverScene
  ? { id: "cedar-remote", name: "cedar", path: "/srv/work/cedar", kind: "ssh" as const, sshHostId: "lab", isRepo: true }
  : { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local" as const, isRepo: true };
// Who already works in the places the menu lists.
const places = scene.startsWith("places-") && scene !== "places-none" || scene === "places"
  ? [["login-fix", worktrees[1]!.path], ["Cedar lead", project.path], ["docs", project.path]].map(([name, worktreePath], index) =>
      agentFixture({ id: `agent-${index}`, name, sessionId: `session-${index}`, projectId: project.id, worktreePath }))
  : [];
useAgentAttention.setState({ displayStates: Object.fromEntries(places.map(({ id }) => [id, "working"])) });
useStore.setState((state) => ({ sessionTitle: Object.fromEntries(places.map(({ sessionId, name }) => [sessionId, name])), projects: scene === "empty" ? [] : [project], agents: places, sshHosts: scene === "cloud" || serverScene
    ? [{ id: "lab", name: "Build box", host: "backend.example.test", port: 22, user: "dure", auth: "key" }] : [],
  accounts: [{ id: accountId, name: "Personal", provider, dir: `/qa/accounts/${accountId}` },
    ...(setupOpen ? [{ id: "qa-2", name: "Projects", provider: "antigravity" as const, dir: "/qa/accounts/antigravity-qa-2" }] : [])],
  installedAgents: setupOpen ? ["claude", "codex", "antigravity"] : automatic ? ["claude", "codex"] : [provider], activeAccounts: { [provider]: accountId },
  uiPrefs: { ...state.uiPrefs, defaultProvider: automatic && !moved ? undefined : provider,
    ...(setupOpen ? { defaultAgentPane: "terminal" as const } : {}) },
  defaultProviderUpgrade: moved ? "moved" : undefined,
}));
useWorkNewStore.setState({ open: true, folderWaits: waits, choices: { projectId: scene === "empty" || older ? null : project.id, hostId: serverScene ? "lab" : null,
  provider, cloud: checkTask ? { kind: "cloud" } : refusal?.worktree, accountId: checkTask || scene === "failed" || refusal || serverScene || (automatic && !untouched) ? null : accountId, ...(automatic ? { autoProvider: untouched ? undefined : true, accountChoice: "app_selected" as const } : {}), model: null, effort: null,
  permission: scene === "server-override" ? "auto_edit" : "inherit", name: null, reportsTo: null,
} });
useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ sending: waits, body: checkTask ? examples.map(([, text]) => text).join("\n") : scene === "empty" ? "" : "Review the cache and explain why the refresh is slow." }));
if (settings || permissions) useStore.setState({
  providerLaunchDefaultsBackend: { id: "local", generation: "generation-1", commandApproval: true },
});
if (settings) {
  const bypass = scene === "settings-on";
  useStore.setState({
    installedAgents: ["claude", "goose", "hermes", "cline", "oh-my-pi"],
    skipPermissions: { hermes: bypass },
    providerLaunchDefaults: { schemaVersion: 1, revision: 1, fingerprint: "sha256:" + "a".repeat(64),
      defaults: { hermes: { permissionMode: bypass ? "bypass_approvals" : "require_approvals" } } },
  });
}
createRoot(document.getElementById("root")!).render(settings ? (
  <main className="grid h-screen place-items-center bg-background text-foreground">
    <div className="w-[620px]"><LaunchPermissions /></div>
  </main>
) : moved || scene.startsWith("auto-settings") ? (
    <div className="flex h-screen items-center justify-center bg-background p-4 text-foreground">
      <div className="w-full max-w-lg"><DefaultProvider showUpgrade /></div>
    </div>
  ) : <div className="flex h-screen bg-background text-foreground" style={narrow ? { width: automatic ? "100%" : checkTask ? OPEN_MIN_WIDTH_PX : 440, margin: "auto" } : undefined}>
    {!narrow && <WorkConversationList className="w-60 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />}
    <main className="relative min-w-0 flex-1"><WorkMain /></main>
  </div>,
);
if (settings) {
  const expand = () => {
    const summary = document.querySelector<HTMLElement>('[data-part="permissions"] summary');
    if (summary) summary.click();
    else requestAnimationFrame(expand);
  };
  requestAnimationFrame(expand);
}
if (scene === "failed" || refusal || checkTask) {
  // Send once. Only the details scene opens the failure.
  let sent = false;
  const step = () => {
    const form = document.querySelector("form");
    const view = document.querySelector<HTMLButtonElement>(`button[aria-label="${t("common.viewErrorDetails")}"]`);
    if (view) return refusal ? undefined : view.click();
    if (form && !sent) { sent = true; form.requestSubmit(); }
    if (!checkTask || !sent) setTimeout(step, 100);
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
if (scene.startsWith("chosen")) {
  const checkout: NewAgentCheckout = scene.startsWith("chosen-worktree")
    ? { kind: "existing", path: worktrees[1]!.path, branch: "agent/login-loop-sends-signed-in-people-back-to-the-form" }
    : { kind: "new", baseBranch: "release/2026-12-with-a-long-name-that-has-to-wrap" };
  const { choices, change } = useWorkNewStore.getState();
  change(withCheckout(choices!, checkout));
}
if (scene.startsWith("if-possible") || scene.startsWith("computers") || scene.startsWith("always-off"))
  useWorkNewStore.getState().change({ cloudIfPossible: true });
if (permissions || scene === "server-permissions-menu" || scene.startsWith("places") || scene.startsWith("branches") || scene.startsWith("computers") || scene.startsWith("always")) {
  // Open the run menu and the requested submenu.
  const label = t(permissions || scene === "server-permissions-menu" ? "agents.chat.permissionLabel" : scene.startsWith("places") ? "work.new.worksIn" : scene.startsWith("branches") ? "work.new.startsFrom" : "work.new.computer");
  const enter = (element: Element) => element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  const step = () => {
    if (document.querySelectorAll('[role="menu"]').length > 1) return;
    const row = [...document.querySelectorAll('[role="menuitem"]')].find((item) => item.textContent?.startsWith(label));
    const button = document.querySelector(`button[aria-label="${t("work.new.runSettings")}"]`);
    if (row) enter(row);
    else if (button && !document.querySelector('[role="menu"]')) enter(button);
    setTimeout(step, 150);
  };
  setTimeout(step, 500);
}
if (scene === "menu" || scene === "chosen-branch-menu") {
  const show = () => {
    const button = document.querySelector<HTMLButtonElement>(`button[aria-label="${t("work.new.runSettings")}"]`);
    if (button) button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    else requestAnimationFrame(show);
  };
  requestAnimationFrame(show);
}
