import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { describe, expect, it } from "vitest";
import { type PageId, settingsNavigationGroups } from "./settingsNav";
import { filterSettingsNavigation, settingsPageFor } from "@/lib/settings/settingsNavigation";
import { setLang, t } from "@/lib/i18n";
import { allShortcuts } from "@/lib/settings/settingsShortcuts";

describe("Settings by subject", () => {
  const nav = settingsNavigationGroups(true, true, true);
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

  it("keeps VM cleanup when there are no SSH hosts, and omits unavailable subjects", () => {
    const local = settingsNavigationGroups(false, false, false);
    for (const route of ["macos", "backends", "workspaces"] as const)
      expect(settingsPageFor(local, route)).toBeUndefined();
    expect(settingsPageFor(local, "environments")).toBe("servers");
  });

  it("finds every ring that can be shown for these accounts", () => {
    for (const p of usageProviders([])) {
      const label = t("settings.appearance.usage.title", { provider: usageProviderName(p) });
      expect(filterSettingsNavigation(nav, label)[0].items[0].target).toBe("usage");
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

it("keeps search destinations for the old agent labels and every folded section", () => {
  setLang("en");
  try {
    const nav = settingsNavigationGroups(true, true, true, true, ["claude","codex"]);
    const expected = new Map<string, string>([
      ["Active account","accounts"], ["Permission prompts skipped","agents"],
      ["Other agents","providers"], ["Default agent pane","agents"],
    ]);
    for (const [route, labels] of Object.entries(nav[0].items[0].sections)) {
      for (const label of labels) expected.set(label, route);
    }
    for (const [label, target] of expected) {
      const results = filterSettingsNavigation(nav,label).flatMap(group => group.items);
      expect(results.some(row => row.id === "agents" && (row.target ?? row.id) === target && row.label === label),label).toBe(true);
    }
  } finally {
    setLang("ko");
  }
});
