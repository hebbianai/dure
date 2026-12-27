import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import { servedLogin } from "@/test/loginUsageFixture";
import { type PageId, settingsNavigationGroups } from "./settingsNav";
import { filterSettingsNavigation, settingsPageFor } from "@/lib/settings/settingsNavigation";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import { allShortcuts } from "@/lib/settings/settingsShortcuts";

describe("Settings by subject", () => {
  const nav = settingsNavigationGroups(true, true, true);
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
      ["mobile", "workspaces", "servers"],
      ["appearance", "storage", "privacy"],
    ]);
  });

  it("retains all old deep links and new update checks", () => {
    for (const [route, page] of Object.entries({
      accounts: "agents", providers: "agents", agentTooling: "agents", usage: "agents",
      general: "appearance", appearance: "appearance", terminal: "terminal",
      mobile: "mobile", workspaces: "workspaces", environments: "servers", backends: "servers",
      storage: "storage", updates: "storage", privacy: "privacy", macos: "privacy",
      notifications: "notifications", shortcuts: "shortcuts",
    })) expect(settingsPageFor(nav, route as PageId)).toBe(page);
  });

  it("keeps VM cleanup and SSH hosts when Backends is hidden, and omits unavailable subjects", () => {
    const local = settingsNavigationGroups(false, false, false);
    for (const route of ["macos", "backends", "workspaces"] as const)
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
      ["terminal", "settings.general.autoSaveDelay.title"],
      ["notifications", "settings.notifications.event.agentMessage.title"],
      ["mobile", "settings.mobilePairing.title"],
      ["updates", "agents.update.auto.title"],
      ["updates", "settings.general.appUpdates.betaTitle"],
      ["macos", "settings.macosPerms.usb.label"],
      ["shortcuts", "app.quickMessage.title"],
      ...allShortcuts().map(s => ["shortcuts", s.command]),
    ]) {
      const results = filterSettingsNavigation(nav, t(label)).flatMap(g => g.items);
      expect(results.some(r => (r.target ?? r.id) === id), label).toBe(true);
    }
  });
});
