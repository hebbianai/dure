import { supportsSkipPermissions } from "@/lib/agents/providerPermissions";
import type { AgentPart, SearchEntry } from "@/lib/settings/settingsNavigation";
import { Bell, Bot, HardDrive, LayoutGrid, Keyboard, Lock, Palette, Server, Smartphone, TerminalSquare, Users } from "lucide-react";
import { t } from "@/lib/i18n";
import { providerLaunchFeatureNames } from "@/lib/settings/providerLaunchFeatures";
import { allShortcuts } from "@/lib/settings/settingsShortcuts";
import { settingsEnglishTranslations } from "@/locales/en/settings";
import type { UsageRecentReport } from "@/lib/ipc";
import { usageProviderName, usageProviders } from "@/lib/usage/accountUsageProfiles";
import { PROVIDERS, type AccountProfile, type Provider } from "@/types";

// The same destinations serve the sidebar, search and links from older clients.
export type PageId = "agents" | "accounts" | "providers" | "agentTooling" | "plugins" | "usage"
  | "terminal" | "shortcuts" | "notifications" | "apps" | "mobile" | "workspaces"
  | "servers" | "backends" | "environments" | "appearance" | "general"
  | "storage" | "updates" | "privacy" | "macos";

const fields = Object.entries(settingsEnglishTranslations)
  .filter(([key, text]) => /\.(title|label|name)$/.test(key) && !key.includes(".dialog.") && !text.includes("{"))
  .map(([key]) => key);

function labels(prefix: string) {
  return fields.filter(key => key.startsWith(`settings.${prefix}.`)).map(key => t(key));
}

function titles(prefix: string, names: string) {
  return names.split(" ").map(name => t(`settings.${prefix}.${name}.title`));
}

// Search the former labels in either language, but focus the current switch.
function keywords(...keys: (keyof typeof settingsEnglishTranslations)[]) {
  return keys.flatMap(key => [t(key), settingsEnglishTranslations[key]]);
}

function page(id: PageId, icon: typeof Bot, label: string, sections: Partial<Record<PageId, SearchEntry[]>>) {
  return { id, icon, label, sections };
}

export function betaSetting(label: string) {
  return [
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
  ].includes(label);
}

export function settingsNavigationGroups(mac: boolean, team: boolean, backends: boolean, personal = false, providers: readonly Provider[] = [], accounts: readonly AccountProfile[] = [], usage: UsageRecentReport | null = null, apps = false) {
  const at = (part: AgentPart, ...labels: string[]) => labels.map(label => ({ part, label }));
  const features = providerLaunchFeatureNames().map(name => t(`settings.general.launchFeature.${name}.title`));
  return [
    { group: t("work.title"), items: [
      page("agents", Bot, t("common.agent"), {
        agents: [...titles("general", "defaultProvider"), t("settings.general.defaultProvider.auto"), t("settings.agents.new"),
          ...at("pane", t("settings.general.defaultAgentPane.title"), t("settings.general.defaultAgentPane.chat"), t("settings.nav.keyword.agentPane")),
          ...at("workingAgents", t("settings.agents.workingLimit.title")),
          ...at("heavyTurns", t("settings.agents.heavyTurns.title"), "dure turn"),
          ...at("permissions", t("settings.agents.permissions"), t("settings.nav.keyword.permissionPrompts"), t("agents.chat.permissionDefault"), t("agents.chat.permissionSkip"), t("settings.providers.capability.skipPermissions"),
            ...providers.filter(supportsSkipPermissions).map(p => t("settings.general.providerSkipPermissions",{ label: PROVIDERS[p].label }))),
          ...at("trusted", t("settings.trustedFolders.title")), ...features],
        accounts: [...at("installed", t("settings.agents.installed"), t("common.installed")), t("settings.accounts.title"), ...at("add", t("settings.accounts.add")),
          ...at("actions", t("settings.accounts.rename"), t("settings.accounts.removeAccount")),
          ...at("next", t("settings.nav.keyword.activeAccount"), t("common.systemDefault"), t("agents.account.defaultCli"), t("settings.agents.next"), t("common.login")),
          ...at("rule", t("settings.recovery.title")), ...at("reset", t("settings.recovery.continueAfterReset")), ...at("projectAccounts", t("settings.projectAccounts.title")), ...providers.map(provider => ({ label: PROVIDERS[provider].label, provider }))],
        providers: [...at("details",...labels("providers"), t("common.details"), t("settings.nav.keyword.wiring"), t("settings.nav.keyword.version"),
          t("common.provider"), t("common.update"), "notify", "CLI", "provider"), ...at("install", t("settings.nav.keyword.otherAgents"), t("settings.providers.install.title"), t("common.install"))],
        agentTooling: [...labels("agentTooling"), t("common.install"), t("settings.nav.keyword.hooks"), t("settings.nav.keyword.checkpoint"),
          t("settings.nav.keyword.skills"), "Dure CLI", "hooks"],
        plugins: [
          t("common.plugin"),
          t("sidebar.plugins.settingsTitle"),
          t("settings.nav.keyword.extensions"),
          t("settings.nav.keyword.pluginCatalog"),
          "Plugins",
          "Extensions",
          "Plugin catalog",
        ],
        usage: [...labels("stats"), ...usageProviders(accounts, usage).map(p => t("settings.appearance.usage.title", { provider: usageProviderName(p) })), t("settings.stats.activity.agentsStarted"), t("settings.stats.activity.workTime"), t("settings.stats.activity.prComposeOpened"),
          t("settings.stats.usage.overviewLabel"), t("settings.stats.tokens.compositionTitle"), t("settings.nav.rings")],
      }),
      page("terminal", TerminalSquare, t("settings.nav.terminal"), {
        terminal: [t("common.terminal"), t("common.editor"), ...labels("terminal"),
          t("settings.appearance.section.terminalFont"), t("settings.nav.textSize"),
          ...titles("appearance", "fontFamily fontSize lineHeight showGitIgnored"),
          ...titles("general", "autoSaveFiles diffWordWrap markdownReviewNotes")],
      }),
      page("shortcuts", Keyboard, t("settings.shortcuts.title"), {
        shortcuts: [...labels("shortcuts"), t("app.quickMessage.title"), t("settings.shortcuts.group.pinpoint"), "Pinpoint", ...allShortcuts().map(s => t(s.command))],
      }),
      page("notifications", Bell, t("settings.notifications.title"), {
        notifications: [...labels("notifications"), t("settings.notifications.sound.none"), t("settings.notifications.test.send"),
          { label: t("agents.nextUp.needsYou"), keywords: keywords("settings.nav.keyword.approvalRequired") },
          { label: t("settings.notifications.event.messages.title"), keywords: keywords("settings.nav.keyword.agentMessage", "settings.nav.keyword.teamMessages") },
          { label: t("settings.notifications.event.sessions.title"), keywords: keywords("settings.nav.keyword.sessionExited", "settings.nav.keyword.terminalBell") }],
      }),
    ] },
    { group: t("settings.nav.connections"), items: [
      ...(mac && apps ? [page("apps", LayoutGrid, t("settings.nav.apps"), {
        apps: [t("settings.mail.title"), t("settings.mail.setup"), t("settings.issues.title")],
      })] : []),
      page("mobile", Smartphone, t("settings.nav.phone"), {
        mobile: [t("settings.mobilePairing.title"), t("settings.mobile.install.pairCta"), t("settings.mobile.devices.title"),
          t("settings.mobile.devices.revoke"), t("settings.mobile.pair.useOneTime"), "QR"],
      }),
      ...(team ? [page("workspaces", Users, t("team.flows.settings.title"), {
        workspaces: [t("team.space.title"), ...(personal ? [t("team.personal.channelsTab")] : []), t("team.flows.settings.members"),
          t("team.flows.settings.leave"), t("team.flows.settings.freeze"), t("team.flows.start.join"), t("team.flows.start.create")],
      })] : []),
      page("servers", Server, t("settings.nav.servers"), {
        ...(backends ? { backends: [t("settings.backends.title"), ...labels("backends"), t("settings.backends.status.outdated"),
          t("settings.backends.status.behind"), t("settings.backends.messages.scope.any"), t("settings.backends.messages.scope.introduced"),
          t("settings.backends.relays.add"), t("settings.nav.serverMessages"), ...features] } : {}),
        servers: [
          t("ssh.hosts.title"),
          t("common.addSshHost"),
          t("ssh.ports.menu"),
          t("settings.nav.keyword.portForwarding"),
          "Port forwarding",
          "SSH",
        ],
        environments: [t("environments.title"), t("environments.suspend"), t("environments.resume"), t("environments.destroy"), "VM"],
      }),
    ] },
    { group: "Dure", items: [
      page("appearance", Palette, t("settings.nav.appearance"), {
        appearance: [t("settings.appearance.title"), ...titles("appearance","theme scheme resourceMonitor"),
          t("settings.appearance.scheme.lightTitle"), t("settings.appearance.scheme.import.action"), t("settings.appearance.section.statusBar")],
        general: [t("settings.common.general"), t("settings.common.app"), ...titles("general","language tabOrder hiddenControls interfaceMode"),
          t("settings.general.dictation.section"), t("settings.general.dictation.model.title"), t("settings.nav.keyword.speechToText"), "Whisper",
          ...(!team && personal ? [t("team.personal.channelsTab")] : []), t("settings.general.interfaceMode.basic"), t("settings.general.interfaceMode.pro"), t("automations.title"), "Automations"],
      }),
      page("storage", HardDrive, t("settings.nav.storage"), {
        storage: [...labels("storage"), t("settings.nav.keyword.paths"), t("settings.nav.keyword.settingsFileLocation"),
          "DURE_HOME", ".dure", "agents.json"],
        updates: [t("settings.general.appUpdates.section"), t("settings.general.appUpdates.check"),
          t("settings.general.appUpdates.installedVersion"), t("settings.general.appUpdates.betaTitle"), t("agents.update.auto.title")],
      }),
      page("privacy", Lock, t("settings.nav.privacy"), {
        privacy: [t("settings.privacy.title"), t("settings.privacy.kept.title"), ...labels("privacy")], ...(mac ? { macos: labels("macosPerms") } : {}),
      }),
    ] },
  ];
}
