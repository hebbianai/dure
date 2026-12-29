import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import { servedLogin } from "@/test/loginUsageFixture";
import { betaSetting, type PageId, settingsNavigationGroups } from "./settingsNav";
import { filterSettingsNavigation, settingsPageFor } from "@/lib/settings/settingsNavigation";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import { allShortcuts } from "@/lib/settings/settingsShortcuts";

describe("Settings by subject", () => {
  const nav = settingsNavigationGroups(true, true, true, false, [], [], null, true);
  it("hides Mail until this desktop supports it", () => {
    expect(settingsPageFor(settingsNavigationGroups(true, true, true), "apps")).toBeUndefined();
    const other = settingsNavigationGroups(false, true, true, false, [], [], null, true);
    expect(settingsPageFor(other, "apps")).toBeUndefined();
  });
  it.each(LANGUAGES)("takes Settings page names from their titles in $id", async ({ id }) => {
    const previous = currentLang();
    await ensureLangLoaded(id);
    setLang(id);
    try {
      const messages = {
        "settings.nav.privacy": ["settings.privacy.notice.body"],
        "settings.nav.phone": [
          "team.notice.hostingRoute", "team.notice.hostingRouteSettings", "team.notice.hostingHub",
          "onboarding.firstSteps.phone.body", "onboarding.firstSteps.phone.action",
        ],
        "team.flows.settings.title": [
          "team.notice.foundingUnsettled", "team.notice.hostingOff", "team.notice.personalOff",
        ],
        "settings.nav.appearance": ["team.notice.personalOff"],
        "settings.nav.servers": [
          "settings.mobile.servers.showInBackends", "agents.nativeChat.error.showBackends",
          "settings.mobile.answers.serverId", "ipc.dureBackend.stoppedOnTheWay", "workspace.backendRelease.action",
          "agents.hostBackend.unreachable", "agents.hostBackend.gone", "agents.hostBackend.replaced",
          "agents.hostBackend.outdated", "agents.hostBackend.moved", "agents.hostBackend.shared",
        ],
      };
      for (const [title, keys] of Object.entries(messages)) {
        const page = t(title);
        for (const key of keys) {
          expect.soft(t(key), key).toContain("{page}");
          expect.soft(t(key, { page }), key).toContain(page);
        }
      }
    } finally {
      setLang(previous);
    }
  });

  it("lists the same destinations in both interface modes", () => {
    expect(nav.map(group => group.items.map(item => item.id))).toEqual([
      ["agents", "terminal", "shortcuts", "notifications"],
      ["apps", "mobile", "workspaces", "servers"],
      ["appearance", "storage", "privacy"],
    ]);
  });

  it("omits retired rows from search and Beta labels", () => {
    for (const label of ["구분선 두께", "미니맵", "고정된 탭을 닫기 전에 확인", "기본 차이점 보기",
      "기본 Diff 파일 트리", "자동 저장 지연", "Claude 스캔 중", "Codex 스캔 중"]) {
      expect.soft(filterSettingsNavigation(nav, label), label).toEqual([]);
      expect.soft(betaSetting(label), label).toBe(false);
    }
  });

  it("retains all old deep links and new update checks", () => {
    for (const [route, page] of Object.entries({
      accounts: "agents", providers: "agents", agentTooling: "agents", plugins: "agents", usage: "agents",
      general: "appearance", appearance: "appearance", terminal: "terminal",
      apps: "apps", mobile: "mobile", workspaces: "workspaces", environments: "servers", backends: "servers",
      storage: "storage", updates: "storage", privacy: "privacy", macos: "privacy",
      notifications: "notifications", shortcuts: "shortcuts",
    })) expect(settingsPageFor(nav, route as PageId)).toBe(page);
  });

  it.each(LANGUAGES)("finds Settings → Agents plugins by English and localized keywords in $id", async ({ id }) => {
    const previous = currentLang();
    await ensureLangLoaded(id);
    setLang(id);
    try {
      const localizedNav = settingsNavigationGroups(true, true, true);
      expect(settingsPageFor(localizedNav, "plugins")).toBe("agents");
      for (const query of [
        "plugins",
        "extensions",
        "catalog",
        t("common.plugin"),
        t("settings.nav.keyword.extensions"),
        t("settings.nav.keyword.pluginCatalog"),
      ]) {
        const results = filterSettingsNavigation(localizedNav, query).flatMap((group) => group.items);
        expect(
          results.some((item) => item.id === "agents" && item.target === "plugins"),
          `${id}:${query}`,
        ).toBe(true);
      }
    } finally {
      setLang(previous);
    }
  });

  it("keeps VM cleanup and SSH hosts when Backends is hidden, and omits unavailable subjects", () => {
    const local = settingsNavigationGroups(false, false, false);
    for (const route of ["macos", "backends", "workspaces", "apps"] as const)
      expect(settingsPageFor(local, route)).toBeUndefined();
    expect(settingsPageFor(local, "environments")).toBe("servers");
    for (const query of [
      "SSH",
      "port forwarding",
      t("settings.nav.keyword.portForwarding"),
      t("common.addSshHost"),
    ]) {
      const results = filterSettingsNavigation(local, query).flatMap((g) => g.items);
      expect(results.some((r) => (r.target ?? r.id) === "servers"), query).toBe(true);
    }
  });

  it("finds every ring that can be shown for these accounts", () => {
    const grokRead = {
      grokLogins: [servedLogin(null, { capturedAt: 1_000 })],
    } as unknown as UsageRecentReport;
    const read = settingsNavigationGroups(true, true, true, false, [], [], grokRead);
    expect(usageProviders([], grokRead)).toContain("grok");
    for (const p of usageProviders([], grokRead)) {
      const label = t("settings.appearance.usage.title", { provider: usageProviderName(p) });
      expect(filterSettingsNavigation(read, label)[0].items[0].target).toBe("usage");
      expect(filterSettingsNavigation(nav, label).length > 0).toBe(p !== "grok");
    }
  });

  it("finds moved controls, notification types and every shortcut by localized name", () => {
    for (const [id, label] of [
      ["terminal", "settings.appearance.lineHeight.title"],
      ["terminal", "settings.general.autoSaveFiles.title"],
      ["notifications", "settings.nav.keyword.agentMessage"],
      ["apps", "settings.mail.title"],
      ["apps", "settings.issues.title"],
      ["mobile", "settings.mobilePairing.title"],
      ["updates", "agents.update.auto.title"],
      ["updates", "settings.general.appUpdates.betaTitle"],
      ["macos", "settings.macosPerms.usb.label"],
      ["macos", "settings.macosPerms.accessibility.v27.label"],
      ["macos", "settings.macosPerms.accessibility.v273.label"],
      ["shortcuts", "app.quickMessage.title"],
      ...allShortcuts().map(s => ["shortcuts", s.command]),
    ]) {
      const results = filterSettingsNavigation(nav, t(label)).flatMap(g => g.items);
      expect(results.some(r => (r.target ?? r.id) === id), label).toBe(true);
    }
  });

  it.each(LANGUAGES)("finds the current notification switches by their old names in $id", async ({ id }) => {
    const previous = currentLang();
    await ensureLangLoaded(id);
    setLang(id);
    try {
      const groups = settingsNavigationGroups(true, true, true);
      for (const [title, keyword, query] of [
        ["agents.nextUp.needsYou", "settings.nav.keyword.approvalRequired", "approval"],
        ["settings.notifications.event.messages.title", "settings.nav.keyword.agentMessage", "messages from agents"],
        ["settings.notifications.event.messages.title", "settings.nav.keyword.teamMessages", "direct messages"],
        ["settings.notifications.event.messages.title", "settings.nav.keyword.teamMessages", "mentions"],
        ["settings.notifications.event.sessions.title", "settings.nav.keyword.sessionExited", "session ended"],
        ["settings.notifications.event.sessions.title", "settings.nav.keyword.terminalBell", "bell"],
      ]) {
        for (const term of [t(title), t(keyword), query]) {
          const hits = filterSettingsNavigation(groups, term).flatMap(group => group.items);
          expect.soft(hits.some(hit => hit.target === "notifications" && hit.label === t(title)), term).toBe(true);
        }
      }
    } finally {
      setLang(previous);
    }
  });
});

it("keeps search destinations for the old agent labels and every folded section", () => {
  setLang("en");
  try {
    const nav = settingsNavigationGroups(true, true, true, true, ["claude","codex"]);
    const expected = {
      agents: ["New agents", "Default agent", "Auto", "New agents open in", "Default agent pane", "Chat",
        "Permissions for new agents", "Permission prompts skipped", "Provider rules", "Don't ask", "Skip approvals",
        "Run Claude Code without permission prompts", "Run Codex without permission prompts", "Code Mode (experimental)", "Folders you trusted"],
      accounts: ["Active account", "Claude Code", "Codex", "AI provider accounts", "Installed agents", "Installed", "System default", "System login",
        "Add account", "Remove account", "Rename", "Next start", "Sign in", "Automatic account recovery · Beta", "Continue when the limit resets"],
      providers: ["CLI", "Raw files", "Agent CLI", "Install another agent", "Other agents", "Completion notification source",
        "Details", "Wiring", "Version", "Provider", "Update", "notify", "provider"],
      agentTooling: ["Agent tooling", "Dure CLI", "Installation status", "Checkpoint", "Skills", "Hooks", "hooks", "Install"],
      plugins: ["Plugins", "Plugin settings", "Extensions", "Plugin catalog"],
      usage: ["Stats and usage", "Scan period", "Daily Intensity", "Aggregation scope", "Providers", "Claude usage", "Codex usage",
        "Usage rings", "Agent Work Time", "Agents Started", "PR compose page opened", "Usage Overview", "Token Composition"],
    };
    for (const [target, labels] of Object.entries(expected)) {
      for (const label of labels) {
        const results = filterSettingsNavigation(nav, label).flatMap(group => group.items);
        expect(results.some(row => row.id === "agents" && (row.target ?? row.id) === target && row.label === label), label).toBe(true);
      }
    }
  } finally {
    setLang("ko");
  }
});

describe("N7: Beta-only feature recognition in Settings search", () => {
  it.each(LANGUAGES)("recognizes Automations, Pinpoint, and VM environments as Beta features in $id", async ({ id }) => {
    const previous = currentLang();
    await ensureLangLoaded(id);
    setLang(id);
    try {
      const localizedNav = settingsNavigationGroups(true, true, true);
      for (const label of [
        t("settings.appearance.resourceMonitor.title"),
        t("settings.appearance.section.statusBar"),
        t("settings.terminal.finalResponseOnly.title"),
        t("automations.title"),
        "Automations",
        t("settings.shortcuts.group.pinpoint"),
        "Pinpoint",
        t("settings.shortcuts.cmd.pinpointSelf"),
        t("settings.shortcuts.cmd.pinpointBrowser"),
        t("environments.title"),
        t("environments.resume"),
        "VM",
      ]) {
        expect(betaSetting(label), `${id}:${label}`).toBe(true);
      }
      for (const label of [
        t("environments.suspend"),
        t("environments.destroy"),
        t("settings.recovery.title"),
      ]) {
        expect(betaSetting(label), `${id}:${label}`).toBe(false);
      }
      for (const [query, expectedTarget] of [
        [t("automations.title"), "general"],
        ["Automations", "general"],
        [t("settings.shortcuts.group.pinpoint"), "shortcuts"],
        ["Pinpoint", "shortcuts"],
        [t("environments.title"), "environments"],
        ["VM", "environments"],
      ] as const) {
        const results = filterSettingsNavigation(localizedNav, query).flatMap((g) => g.items);
        expect(
          results.some((item) => (item.target ?? item.id) === expectedTarget),
          `${id}:${query}`,
        ).toBe(true);
      }
    } finally {
      setLang(previous);
    }
  });
});
