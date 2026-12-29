import type { AgentPart } from "@/lib/settings/settingsNavigation";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Disclosure } from "@/components/ui/disclosure";
import { Button } from "@/components/ui/button";
import { PageTitle } from "./PageTitle";
import { AppUpdatesSection } from "./AppUpdatesSection";
import { AgentSettings, InterfaceSettings } from "./GeneralPage";
import { EnvironmentsPage } from "./EnvironmentsPage";
import { SshHostsSection } from "./SshHostsSection";
import { BackendsPage } from "@/components/settings/BackendsPage";
import { AppsPage } from "@/components/settings/AppsPage";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { AgentToolingPage } from "@/components/settings/AgentToolingPage";
import { PluginsSettingsSection } from "@/components/settings/PluginsSettingsSection";
import { PrivacyPage } from "@/components/settings/PrivacyPage";
import { MacosPermsPage } from "@/components/settings/MacosPermsPage";
import { MobileConnectivityPage } from "@/components/settings/MobileConnectivityPage";
import { NotificationsPage } from "@/components/settings/NotificationsPage";
import { StatsPage } from "@/components/settings/StatsPage";
import { ChevronLeft, X } from "lucide-react";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@/components/ui/dialog";
import { IconButton } from "@/components/ui/icon-button";
import { TerminalPage } from "@/components/settings/TerminalPage";
import { CloudPushes } from "@/components/settings/CloudPushes";
import { ProjectAccountsSection } from "@/components/settings/ProjectAccountsSection";
import { ProjectReaderSection } from "@/components/settings/ProjectReaderSection";
import { CloudUses } from "@/components/settings/CloudUses";
import { TrustedFolders } from "@/components/settings/TrustedFolders";
import { AppearancePage, UsageIndicators } from "@/components/settings/AppearancePage";
import { ShortcutsPage } from "@/components/settings/ShortcutsPage";
import { SearchField } from "@/components/ui/search-field";
import { StoragePage } from "@/components/settings/StoragePage";
import { SidebarGroupLabel, sidebarLabelTone } from "@/components/sidebar/SidebarItems";
import { cn } from "@/lib/utils";
import { mailSupported } from "@/lib/ipc/mailConnections";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { t } from "@/lib/i18n";
import { filterSettingsNavigation, settingsPageFor } from "@/lib/settings/settingsNavigation";
import { betaSetting, type PageId, settingsNavigationGroups } from "./settingsNav";
import { useSettingsAccounts } from "./useAccountsPageState";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import { resolveEffectiveInterfaceMode } from "@/lib/workspace/pane/interfaceMode";
import { useBackendsPageShown } from "@/components/settings/useBackendsPageState";
import { useWorkspaceSettings } from "@/components/team/useWorkspaceSettings";
import { personalSpace } from "@/lib/team/personalSpace";
import { teamSpace } from "@/lib/team/teamSpace";
import { PersonalSpaceSwitch, TeamWorkspacesSettings } from "@/components/team/flows/TeamWorkspacesSettings";

import type { Provider } from "@/types";

export type { PageId };

type Destination = {
  route: PageId;
  part?: AgentPart;
  label?: string;
  focusPage?: boolean;
  server?: string;
  provider?: Provider;
  readerProject?: string;
  projectAccountsProject?: string;
};

export function SettingsDialog({
  onClose,
  initialPage,
  initialServer,
  initialProvider,
  initialReaderProject,
  initialProjectAccountsProject,
}: {
  onClose: () => void;
  initialPage?: PageId;
  initialServer?: string;
  initialProvider?: Provider;
  initialReaderProject?: string;
  initialProjectAccountsProject?: string;
}) {
  const mac = isMacPlatform();
  const [apps, setApps] = useState(false);
  useEffect(() => {
    if (mac) void mailSupported().then(setApps);
  }, [mac]);
  const { team, personal, personalPage } = useWorkspaceSettings();
  const backends = useBackendsPageShown();
  useEffect(() => {
    teamSpace.look();
    personalSpace.look();
  }, []);

  const [trusted, setTrusted] = useState(false);
  const [query, setQuery] = useState("");
  const [narrowNavOpen, setNarrowNavOpen] = useState(false);
  const [destination, show] = useState<Destination>({
    route: initialPage ?? "appearance",
    server: initialServer,
    provider: initialProvider,
    readerProject: initialReaderProject,
    projectAccountsProject: initialProjectAccountsProject,
  });
  const { route, label, server } = destination;
  const previous = useRef({
    initialPage,
    initialServer,
    initialProvider,
    initialReaderProject,
    initialProjectAccountsProject,
  });
  useEffect(() => {
    if (
      previous.current.initialPage === initialPage &&
      previous.current.initialServer === initialServer &&
      previous.current.initialProvider === initialProvider &&
      previous.current.initialReaderProject === initialReaderProject &&
      previous.current.initialProjectAccountsProject === initialProjectAccountsProject
    ) {
      return;
    }
    previous.current = {
      initialPage,
      initialServer,
      initialProvider,
      initialReaderProject,
      initialProjectAccountsProject,
    };
    // Opening Settings while it is open, as ⌘, does, keeps the page and
    // whatever runs in it.
    if (!initialPage) return;
    show({
      route: initialPage,
      server: initialServer,
      provider: initialProvider,
      readerProject: initialReaderProject,
      projectAccountsProject: initialProjectAccountsProject,
    });
    setQuery("");
    setNarrowNavOpen(false);
  }, [initialPage, initialServer, initialProvider, initialReaderProject, initialProjectAccountsProject]);
  const providers = useAvailableProviders();
  const accounts = useSettingsAccounts();
  // Search finds the Grok Build switch only while the page has it.
  const usage = useAccountUsageReport("grok", query !== "");
  const mode = useInterfaceMode();
  const nav = useMemo(
    () => settingsNavigationGroups(mac, team, backends, personal?.offered, providers, accounts, usage, apps),
    [mac, apps, team, backends, personal?.offered, providers, accounts, usage],
  );
  const page = settingsPageFor(nav, route) ??
    (route === "macos" ? "privacy" : route === "backends" ? "servers" : "appearance");
  const filteredNav = filterSettingsNavigation(nav, query);
  const items = filteredNav.flatMap(group => group.items);
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const searching = Boolean(query.trim());

  // Only a committed result opens a panel. Typing must not trigger scans or pairing.
  function choose(item: typeof items[number]) {
    show(item.target
      ? { route: item.target, label: item.label, part: item.part, provider: item.provider }
      : { route: item.id, focusPage: searching });
    setQuery("");
    setNarrowNavOpen(false);
  }

  function move(index: number) {
    if (!items.length) return;
    const next = items[(index + items.length) % items.length];
    if (!searching) choose(next);
    document.getElementById(buttonId(next))?.focus();
  }

  function buttonId(item: typeof items[number]) {
    return searching ? `settings-result-${items.indexOf(item)}` : `settings-nav-${item.id}`;
  }

  useLayoutEffect(() => {
    if (!root) return;
    root.scrollTop = 0;
    // A lower section can share the page's route. Only follow explicit targets.
    if (route === page && !label) {
      if (destination.focusPage) root.focus({ preventScroll: true });
      return;
    }
    const section = root.querySelector<HTMLElement>(`[data-section="${route}"]`);
    const { part } = destination;
    const installed = root.querySelector<HTMLElement>("[data-provider][data-destination] > details");
    const scope = installed ?? section ?? root;
    const agent = part === "install" ? root.querySelector<HTMLElement>("[data-install-agents]")
      : route === "providers" ? installed?.querySelector<HTMLElement>("[data-provider-details]")
      : part === "rule" ? scope.querySelector<HTMLElement>('[data-slot="account-recovery-settings"]')
      : part ? scope.querySelector<HTMLElement>(`[data-part="${part}"]`) : null;
    const row = label && !agent && Array.from(scope.querySelectorAll<HTMLElement>("[data-setting], [aria-label]"))
      .find(el => el.dataset.setting === label || el.getAttribute("aria-label") === label);
    const target = agent || row || installed || section?.querySelector<HTMLElement>(":scope > summary") || section;
    for (let ancestor = target; ancestor && ancestor !== root; ancestor = ancestor.parentElement) {
      if (ancestor instanceof HTMLDetailsElement) ancestor.open = true;
    }
    target?.scrollIntoView?.({ block: row || agent ? "center" : page === "agents" ? "start" : "nearest" });
    if (label) {
      const focus = target ?? root;
      if (focus.tabIndex < 0) focus.tabIndex = -1;
      focus.focus({ preventScroll: true });
    }
  }, [destination, page, label, route, root]);

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        showCloseButton={false}
        onEscapeKeyDown={event => {
          if (!query) return;
          event.preventDefault();
          setQuery("");
          search.current?.focus();
        }}
        onInteractOutside={(e) => e.preventDefault()}
        // 1080×720 is the comp's frame (2496:59514). Height used to be 86vh
        // alone, which outgrew the comp on any window taller than ~840px
        // (owner report 2026-09-09); the comp now caps it and 86vh only
        // shrinks it on short windows.
        style={{
          width: "min(94vw, 1080px)",
          maxWidth: "1080px",
          height: "min(86vh, 720px)",
        }}
        // The dialog is built from the window's own two surfaces (owner call
        // 2026-09-09): its nav is the sidebar — DialogContent's own material
        // since every dialog moved to it the same day — and its page is the
        // terminal surface (below). Depth stays the shadow's job.
        className="block gap-0 overflow-hidden p-px"
      >
        <DialogTitle className="sr-only">{t("settings.dialog.title")}</DialogTitle>
        <div
          data-slot="settings-dialog-layout"
          data-narrow-nav={narrowNavOpen ? "open" : "closed"}
          className="flex h-full min-h-0 w-full"
        >

        <div
          data-slot="settings-dialog-nav"
          className={cn(
            "flex-col pt-3 sm:flex sm:w-[270px] sm:shrink-0",
            narrowNavOpen ? "flex w-full" : "hidden",
          )}
        >
          <div className="flex h-6 items-center justify-between px-4">
            <span className="truncate text-xs font-semibold text-muted-foreground">
              {t("settings.dialog.title")}
            </span>
            {narrowNavOpen && (
              <DialogClose asChild>
                <IconButton
                  title={t("common.close")}
                  showTooltip={false}
                  className="sm:hidden"
                >
                  <X />
                </IconButton>
              </DialogClose>
            )}
          </div>
          <div className="px-3 pt-2">
            <SearchField
              ref={search}
              value={query}
              onClear={() => setQuery("")}
              onChange={event => setQuery(event.target.value)}
              onKeyDown={event => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                  event.preventDefault();
                  const current = searching ? -1 : items.findIndex(item => item.id === page);
                  move(event.key === "ArrowDown" ? current + 1 : Math.max(0, current) - 1);
                } else if (event.key === "Enter" && items.length) {
                  event.preventDefault();
                  choose(items[0]);
                }
              }}
              placeholder={t("settings.dialog.search.placeholder")}
              inputClassName="h-8"
            />
          </div>
          <div role={searching ? undefined : "tablist"} aria-orientation={searching ? undefined : "vertical"}
            aria-label={searching ? undefined : t("settings.dialog.title")}
            className="mt-1 flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-3 pt-2 pb-3">
            {filteredNav.map(({ group, items: links }) => (
              <div key={group} className="flex flex-col">
                <SidebarGroupLabel>{group}</SidebarGroupLabel>
                <div className="flex flex-col gap-0.5">
                  {links.map(item => {
                    const selected = !searching && item.id === page;
                    return (
                      <button type="button" key={buttonId(item)} id={buttonId(item)}
                        role={searching ? "button" : "tab"}
                        aria-selected={searching ? undefined : selected}
                        tabIndex={searching || selected ? 0 : -1}
                        onKeyDown={event => {
                          if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                          event.preventDefault();
                          move(items.indexOf(item) + (event.key === "ArrowDown" ? 1 : -1));
                        }}
                        onClick={() => choose(item)}
                        className={cn(
                          "group/label flex min-h-8 items-center gap-2 rounded-md px-2 py-1 text-left",
                          sidebarLabelTone(selected),
                          selected ? "bg-glass-tint-selected" : "hover:bg-glass-tint-hover",
                        )}
                      >
                        <item.icon className="size-3.5 shrink-0" />
                        <span className="text-xs">{item.label}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            ))}
            {filteredNav.length === 0 && (
              <p className="px-2 pt-1 text-xs text-muted-foreground">
                {t("settings.dialog.search.noMatch", { query: query.trim() })}
              </p>
            )}
          </div>
        </div>
        <div
          data-slot="settings-dialog-page"
          className={cn(
            "min-w-0 flex-1 flex-col sm:flex sm:rounded-l-[9px] sm:bg-glass-hairline sm:pl-px sm:shadow-[var(--glass-shadow-sheet-edge)]",
            narrowNavOpen ? "hidden" : "flex",
          )}
        >
          {/* The page is the terminal's surface: the palette background at the
              user's surface alpha, exactly what a terminal pane paints. */}
          <div className="flex min-h-0 flex-1 flex-col rounded-[9px] bg-surface-terminal text-foreground">
            {/* Dialog chrome stays outside the page scroller, so its controls
                never compete with the page scrollbar for the right edge. */}
            <div
              data-slot="settings-dialog-header"
              className="flex h-12 shrink-0 items-center justify-between px-3.5 sm:justify-end"
            >
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="gap-1 px-2 text-xs text-muted-foreground sm:hidden"
                onClick={() => setNarrowNavOpen(true)}
              >
                <ChevronLeft aria-hidden="true" className="size-3.5" />
                {t("settings.dialog.title")}
              </Button>
              <DialogClose asChild>
                <IconButton title={t("common.close")} showTooltip={false}>
                  <X />
                </IconButton>
              </DialogClose>
            </div>
            <div ref={setRoot} tabIndex={-1}
              data-slot="settings-dialog-scroll-page"
              className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto px-5 pt-2 pb-11 [mask-image:linear-gradient(to_bottom,transparent_0,black_16px)] sm:mr-3 sm:pt-4 sm:pr-6 sm:pl-9"
            >
              {label && mode === "basic" && betaSetting(label) && (
                <div data-setting={label} className="flex items-center justify-between gap-3 text-sm">
                  {t("settings.nav.beta", { label })}
                  {resolveEffectiveInterfaceMode(mode).selectable && (
                    <Button variant="outline" size="sm" onClick={() => show({ route: "general", label: t("settings.general.interfaceMode.title") })}>
                      {t("settings.general.interfaceMode.title")}
                    </Button>
                  )}
                </div>
              )}
              {page === "agents" && (
                <>
                  <PageTitle title={t("common.agent")} />
                  <AgentSettings />
                  <AccountsPage embedded target={destination} />
                  <ProjectAccountsSection
                    targetProject={destination.projectAccountsProject}
                    targetServer={destination.server}
                  />
                  <ProjectReaderSection readerProject={destination.readerProject} />
                  <Disclosure label={t("settings.trustedFolders.title")} data-part="trusted" open={trusted} onOpenChange={setTrusted}
                    summaryClassName="text-sm">{trusted && <TrustedFolders />}</Disclosure>
                  <CloudUses />
                  <CloudPushes />
                  {([
                    ["agentTooling", t("settings.agentTooling.title"), () => <AgentToolingPage />],
                    ["plugins", t("common.plugin"), () => <PluginsSettingsSection />],
                    ["usage", t("settings.stats.title"), () => <><UsageIndicators /><StatsPage /></>],
                  ] as const).map(([id, title, body]) => (
                    <Disclosure key={id} label={title} data-section={id}
                      open={route === id}
                      onOpenChange={open => {
                        if (open !== (route === id)) show({ route: open ? id : "agents", server });
                      }}
                      summaryClassName="text-sm" bodyClassName="mt-4 flex flex-col gap-4">
                      {route === id && body()}
                    </Disclosure>
                  ))}
                </>
              )}
              {page === "appearance" && (
                <>
                  <PageTitle title={t("settings.nav.appearance")} />
                  {route === "general" && (!label || label === t("settings.common.general")) && (
                    <div className="flex flex-wrap gap-2">
                      <Button variant="outline" size="sm" onClick={() => show({ route: "updates" })}>{t("settings.general.appUpdates.section")}</Button>
                      <Button variant="outline" size="sm" onClick={() => show({ route: "agents" })}>{t("common.agent")}</Button>
                      <Button variant="outline" size="sm" onClick={() => show({ route: "terminal" })}>{t("common.editor")}</Button>
                    </div>
                  )}
                  <div>
                    <InterfaceSettings />
                    <AppearancePage />
                    {personalPage === "appearance" && personal && <PersonalSpaceSwitch on={personal.on} unavailable={personal.unavailable === true} />}
                  </div>
                </>
              )}
              {page === "terminal" && <TerminalPage />}
              {page === "shortcuts" && <ShortcutsPage />}
              {page === "notifications" && <NotificationsPage />}
              {page === "apps" && <AppsPage />}
              {page === "mobile" && (
                <MobileConnectivityPage
                  onShowBackend={id => {
                    setQuery("");
                    show({ route: "backends", server: id });
                  }}
                  onShowUpdates={() => {
                    setQuery("");
                    show({ route: "updates" });
                  }}
                />
              )}
              {page === "workspaces" && <TeamWorkspacesSettings onClose={onClose} />}
              {page === "servers" && (
                <>
                  {backends ? (
                    <BackendsPage
                      onClose={onClose}
                      shown={server}
                      onOpenAccounts={(backendId, targetProvider) => {
                        setQuery("");
                        show({
                          route: "accounts",
                          server: backendId,
                          provider: targetProvider,
                        });
                      }}
                    />
                  ) : (
                    <PageTitle title={t("settings.nav.servers")} />
                  )}
                  <SshHostsSection first={!backends} onClose={onClose} />
                  <div data-section="environments" className="flex flex-col gap-6"><EnvironmentsPage onClose={onClose} /></div>
                </>
              )}
              {page === "storage" && (
                <>
                  <PageTitle title={t("settings.nav.storage")} />
                  <AppUpdatesSection />
                  <div data-section="storage" className="flex flex-col gap-6"><StoragePage /></div>
                </>
              )}
              {page === "privacy" && (
                <>
                  <PrivacyPage />
                  {mac && <div data-section="macos" className="flex flex-col gap-6"><MacosPermsPage /></div>}
                </>
              )}
            </div>
          </div>
        </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
