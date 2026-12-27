import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import { servedLogin } from "@/test/loginUsageFixture";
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
