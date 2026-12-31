// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import type { TeamFlowsActions, TeamFlowsSnapshot } from "@/lib/team/flows/flowsModel";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { StartCurrentBackend } from "@/components/agents/StartCurrentBackend";
import { ServerPhones } from "./ServerPhones";
import { onOpenSettings, openSettingsPage } from "@/lib/settings/settingsBus";
import { resetPluginViewCatalogForTests } from "@/components/plugins/usePluginViewCatalog";
import type { PageId } from "./settingsNav";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";
import * as projects from "@/lib/ipc/dureProjects";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const reads = vi.hoisted(()=>({
  get:vi.fn(),
  trust:vi.fn(),
  home:vi.fn(async()=>({appRoot:"/demo"})),
  plugins:vi.fn(async()=>({schema_version:2 as const,outcomes:[]})),
}));
vi.mock("@/lib/ipc/dureWorkspaceEnvironment", async original => ({
  ...await original<typeof import("@/lib/ipc/dureWorkspaceEnvironment")>(),
  listEnvironments: async () => ({
    authority: "local",
    resumeAvailable: true,
    environments: [{ id: "cedar", name: "Cedar", status: "suspended", canSuspend: true, connection: {} }],
  }),
}));
vi.mock("@/lib/ipc/hmux",async original=>({...await original<typeof import("@/lib/ipc/hmux")>(),appHomeInfo:reads.home}));
vi.mock("@/lib/ipc/plugins",async original=>({...await original<typeof import("@/lib/ipc/plugins")>(),durePluginCatalogV2:reads.plugins}));
vi.mock("@/lib/ipc/dureBackendProfiles",async original=>({
  ...await original<typeof import("@/lib/ipc/dureBackendProfiles")>(),
  listDureBackendProfiles: async()=>[{id:"local",kind:"local",default:true},{id:"work-server",kind:"ssh"}],
}));
vi.mock("@/lib/ipc/dureAccountRecovery",async original=>({
  ...await original<typeof import("@/lib/ipc/dureAccountRecovery")>(),
  createAccountRecoveryClient:(profile:string)=>({get:(provider:string,...args:unknown[])=>reads.get(profile,provider,...args)}),
}));
vi.mock("./useTrustedFolders",()=>({useTrustedFolders:()=>{reads.trust();return {places:[]}}}));
vi.mock("./useProjectAccountsSettings",()=>({useProjectAccountsSettings:()=>({places:[],save:vi.fn(),clear:vi.fn(),refresh:vi.fn()})}));
beforeEach(()=>{
  reads.get.mockReset().mockImplementation(async (profileId,providerId)=>({
    providerId,profiles:[],policy:null,routeAuthority:{profileId},agentRan:null,
  }));
  reads.trust.mockReset();
  reads.home.mockClear();
  reads.plugins.mockReset().mockResolvedValue({ schema_version: 2, outcomes: [] });
  useStore.setState({installedAgents:["claude","codex"],accounts:[]});
});
const installed = ()=>document.querySelector('[data-section="accounts"]');
const rule = ()=>document.querySelector<HTMLElement>('[data-slot="account-recovery-settings"]');
const providerRow = (p:string)=>document.querySelector<HTMLDetailsElement>(`section[data-provider="${p}"] > details`)!;

vi.mock("@/components/settings/MobileConnectivityPage", () => ({
  MobileConnectivityPage: ({ onShowBackend }: { onShowBackend: (id: string) => void }) => (
    <>
      <div>Mobile page body</div>
      <ServerPhones onShowBackend={onShowBackend} onPair={undefined} servers={{
        rows: [{
          server: { profileId: "box", name: "Build" },
          read: { kind: "read", phones: { state: "needs_update" } },
          removing: undefined, unconfirmed: undefined,
        }],
        sshHosts: [], loaded: true, devices: vi.fn(), read: vi.fn(), expectChange: vi.fn(), retry: vi.fn(), remove: vi.fn(),
      }} />
    </>
  ),
}));

const backendsShown = vi.hoisted(() => ({ value: true }));
vi.mock("./useBackendsPageState", () => ({
  useBackendsPageShown: () => backendsShown.value,
}));
vi.mock("./BackendsPage", () => ({
  BackendsPage: ({ shown }: { shown?: string }) => <div data-testid="shown-server">{shown}</div>,
}));

const space = vi.hoisted(() => ({
  says: undefined as { offered: boolean; link: boolean; hosted: number } | undefined,
  look: vi.fn(),
}));
vi.mock("@/lib/team/teamSpace", () => ({ teamSpace: { look: space.look } }));
vi.mock("@/components/team/TeamSpaceRoot", () => ({
  useTeamSpace: () => space.says,
  useChannelsTabShown: () => false,
}));

afterEach(() => {
  cleanup();
  resetPluginViewCatalogForTests();
  backendsShown.value = true;
  space.says = undefined;
});

describe("Settings destinations", () => {
  const previous = currentLang();
  afterEach(() => setLang(previous));

  it.each(LANGUAGES)("opens Servers from its phone card in $id", async ({ id }) => {
    await ensureLangLoaded(id);
    setLang(id);
    const page = t("settings.nav.servers");
    render(<SettingsDialog onClose={vi.fn()} initialPage="mobile" />);
    const label = t("settings.mobile.servers.showInBackends", { page });
    expect(label).toContain(page);
    fireEvent.click(screen.getByRole("button", { name: `${label}: Build` }));
    expect(screen.getByRole("tab", { name: page, selected: true })).toBeTruthy();
    expect(screen.getByTestId("shown-server").textContent).toBe("box");
  });

  it.each(LANGUAGES)("opens Servers for a blocked backend in $id", async ({ id }) => {
    await ensureLangLoaded(id);
    setLang(id);
    const page = t("settings.nav.servers");
    render(<StartCurrentBackend app="1" starting={false} inTheWay onStart={vi.fn()} />);
    const button = screen.getByRole("button");
    expect(button.textContent).toContain(page.toLocaleLowerCase(id));
    const opened = vi.fn();
    const stop = onOpenSettings(opened);
    fireEvent.click(button);
    stop();
    expect(opened).toHaveBeenCalledOnce();
    render(<SettingsDialog onClose={vi.fn()} initialPage={opened.mock.calls[0][0] as PageId} />);
    expect(screen.getByRole("tab", { name: page, selected: true })).toBeTruthy();
  });

  it.each(LANGUAGES)("reports hosting.personal_off without naming a Settings page in $id", async ({ id }) => {
    await ensureLangLoaded(id);
    setLang(id);
    const view = render(<TeamNoticeText notice={{ reason: "hosting.personal_off" }} />);
    expect(view.container.textContent).toBe(t("team.notice.personalOffNoSwitch"));
    expect(view.container.textContent).not.toContain(t("settings.dialog.title"));
  });
});

describe("SettingsDialog", () => {
  it("scrolls to the author project's reader after the backend resolves its folder", async () => {
    const previous = useStore.getState().projects;
    const read = vi.spyOn(projects, "readProjectReader").mockResolvedValue({
      projectId: "run-name", reader: null, readerId: null, ended: false, paths: ["src/"],
      authority: testDureBackendRouteAuthority("dure-local", "generation"),
    });
    const scroll = vi.fn();
    const before = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scroll;
    try {
      useStore.setState({ projects: [{ id: "desktop", kind: "local", path: "/app", isRepo: true, name: "Payments" }] });
      render(<SettingsDialog initialPage="agents" initialTarget={{ readerProject: "desktop" }} onClose={vi.fn()} />);
      const field = await screen.findByRole("combobox", { name: "Payments" });
      await waitFor(() => expect(document.activeElement).toBe(field));
      expect(scroll.mock.contexts).toContain(field);
    } finally {
      if (before) HTMLElement.prototype.scrollIntoView = before;
      else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
      read.mockRestore();
      useStore.setState({ projects: previous });
    }
  });

  it("opens on appearance and language without reading accounts", () => {
    // 첫 방문 랜딩은 가장 단순한 페이지여야 한다(철학 불변조건 11: 간결한
    // 기본값). Accounts는 설정 중 가장 복잡한 표면이라 기본 랜딩으로 부적합.
    render(<SettingsDialog onClose={vi.fn()} />);

    expect(screen.getByText(t("settings.general.language.title"))).toBeTruthy();
    expect(installed()).toBeNull();
  });

  it("starts a page at the top and only scrolls to its same-route section for a specific search result", () => {
    render(<SettingsDialog initialPage="storage" onClose={vi.fn()} />);
    const content = document.querySelector<HTMLElement>('[data-slot="settings-dialog-scroll-page"]')!;
    const section = content.querySelector<HTMLElement>('[data-section="storage"]')!;
    const scroll = vi.fn();
    section.scrollIntoView = scroll;
    const page = t("settings.nav.storage");
    content.scrollTop = 360;
    fireEvent.click(screen.getByRole("tab", { name: page }));
    expect(content.scrollTop).toBe(0);
    expect(scroll).not.toHaveBeenCalled();

    const search = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    fireEvent.change(search, { target: { value: t("settings.nav.keyword.paths") } });
    fireEvent.keyDown(search, { key: "Enter" });
    expect(scroll).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(section);

    content.scrollTop = 190;
    fireEvent.change(search, { target: { value: page } });
    fireEvent.keyDown(search, { key: "Enter" });
    expect(content.scrollTop).toBe(0);
    expect(scroll).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(content);
  });

  it("keeps a single page title above the theme section", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const page = document.querySelector('[data-slot="settings-dialog-scroll-page"]');
    expect(page?.querySelectorAll("h2")).toHaveLength(1);
    expect(screen.getByRole("heading", { level: 3, name: t("settings.appearance.theme.title") })).toBeTruthy();
  });

  it("still honors an explicit initialPage", () => {
    render(<SettingsDialog onClose={vi.fn()} initialPage="accounts" />);

    expect(installed()).toBeTruthy();
  });

  it("keeps its page when Settings is asked for again without one, as by ⌘,", () => {
    const { rerender } = render(<SettingsDialog onClose={vi.fn()} initialPage="accounts" />);
    rerender(<SettingsDialog onClose={vi.fn()} />);
    expect(installed()).toBeTruthy();
    rerender(<SettingsDialog onClose={vi.fn()} initialPage="appearance" />);
    expect(installed()).toBeNull();
  });

  it("finds folded settings and opens the matching section only on Enter", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    expect(screen.getByRole("tab", { name: t("settings.nav.phone") })).toBeTruthy();
    fireEvent.change(input, { target: { value: t("settings.accounts.rename") } });
    expect(installed()).toBeNull();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(installed()).toBeTruthy();
    expect(screen.getByRole("tab", { name: t("common.agent"), selected: true })).toBeTruthy();
  });

  it("focuses the actual setting even when searching from another page", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    const title = t("settings.terminal.copyOnSelect.title");
    fireEvent.change(input, { target: { value: title } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(document.activeElement?.getAttribute("data-setting")).toBe(title);
  });

  it("focuses the grouped notification switch when searching for the former bell switch", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    fireEvent.change(input, { target: { value: "터미널 벨" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(document.activeElement?.getAttribute("data-setting")).toBe("세션과 터미널");
  });

  it.each(["settings.terminal.finalResponseOnly.title", "settings.appearance.resourceMonitor.title",
    "settings.shortcuts.cmd.pinpointBrowser", "settings.shortcuts.cmd.pinpointSelf",
  ])("focuses %s directly from search", (key) => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    const label = t(key);
    fireEvent.change(input, { target: { value: label } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(document.activeElement?.getAttribute("data-setting")).toBe(label);
  });

  it.each(["Interface mode", "인터페이스 모드"])("takes a search for %s to Appearance and language", (label) => {
    render(<SettingsDialog onClose={vi.fn()} initialPage="terminal" />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    fireEvent.change(input, { target: { value: label } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getByRole("tab", { name: t("settings.nav.appearance"), selected: true })).toBeTruthy();
    expect(screen.queryByText(label)).toBeNull();
  });

  it("focuses Resume when the VM list arrives after the search selection", async () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    const label = t("environments.resume");
    fireEvent.change(input, { target: { value: label } });
    fireEvent.keyDown(input, { key: "Enter" });
    const resume = await screen.findByRole("button", { name: label });
    expect(document.activeElement === resume).toBe(true);
  });

  it("opens Automations directly from Settings search", () => {
    const close = vi.fn();
    render(<SettingsDialog onClose={close} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    fireEvent.change(input, { target: { value: t("automations.title") } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(close).toHaveBeenCalledOnce();
    expect(useWindowSidebarStore.getState().tab).toBe("automations");
  });

  it("keeps the close control in a fixed header above the scrolling page", () => {
    const onClose = vi.fn();
    render(<SettingsDialog onClose={onClose} />);

    const close = screen.getByRole("button", { name: t("common.close") });
    const header = close.closest('[data-slot="settings-dialog-header"]');
    const scrollPage = document.querySelector(
      '[data-slot="settings-dialog-scroll-page"]',
    );

    expect(header).not.toBeNull();
    expect(header?.nextElementSibling).toBe(scrollPage);
    expect(scrollPage?.contains(close)).toBe(false);

    fireEvent.click(close);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("lists Workspaces only where the team's source is mounted", () => {
    const workspaces = t("team.flows.settings.title");
    render(<SettingsDialog onClose={vi.fn()} />);
    expect(screen.getByRole("tab", { name: t("settings.nav.appearance") })).toBeTruthy();
    expect(screen.queryByRole("tab", { name: workspaces })).toBeNull();
    cleanup();

    // Opened on it without the source, Settings lands where it always does.
    render(<SettingsDialog onClose={vi.fn()} initialPage="workspaces" />);
    expect(screen.getByText(t("settings.general.language.title"))).toBeTruthy();
    cleanup();

    const snapshot: TeamFlowsSnapshot = {
      hosting: { available: true, phones: [] },
      invites: new Map(),
      waiting: new Map(),
      joins: [],
      workspaces: [],
      hosted: [],
    };
    render(
      <TeamFlowsProvider
        source={{ snapshot, actions: { readHosting: async () => {} } as TeamFlowsActions }}
      >
        <SettingsDialog onClose={vi.fn()} initialPage="workspaces" />
      </TeamFlowsProvider>,
    );
    expect(screen.getByRole("heading", { name: workspaces })).toBeTruthy();
    expect(screen.queryAllByRole("switch")).toEqual([]);
    expect(screen.getByText(t("team.flows.settings.empty"))).toBeTruthy();
  });

  it("asks for team chat's switch as it opens, since an offer from the CLI tells no window", () => {
    space.look.mockClear();
    const { rerender } = render(<SettingsDialog onClose={vi.fn()} />);
    rerender(<SettingsDialog onClose={vi.fn()} />);
    expect(space.look).toHaveBeenCalledTimes(1);
  });

  it("shows no personal workspace switch on Appearance or Workspaces", () => {
    render(<SettingsDialog onClose={vi.fn()} initialPage="appearance" />);
    expect(screen.queryByRole("tab", { name: t("team.flows.settings.title") })).toBeNull();
    expect(screen.queryByText(/Unread from this computer/i)).toBeNull();
    expect(screen.queryByText(/Channels tab/i)).toBeNull();
    cleanup();

    space.says = { offered: true, link: true, hosted: 0 };
    render(<SettingsDialog onClose={vi.fn()} initialPage="workspaces" />);
    expect(screen.getAllByRole("switch")).toEqual([screen.getByRole("switch", { name: t("team.space.title") })]);
  });

  it("lists Phone and finds pairing under the former Mobile name", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const mobile = t("settings.mobilePairing.title");
    expect(screen.getByRole("tab", { name: t("settings.nav.phone") })).toBeTruthy();
    expect(screen.getByRole("tab", { name: t("settings.nav.terminal") })).toBeTruthy();
    fireEvent.change(screen.getByPlaceholderText(t("settings.dialog.search.placeholder")), {
      target: { value: mobile },
    });
    expect(screen.queryByText("Mobile page body")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: mobile }));
    expect(screen.getByText("Mobile page body")).toBeTruthy();
  });

  it("lists Workspaces wherever team chat is offered, on or off", () => {
    const listed = () => screen.queryByRole("tab", { name: t("team.flows.settings.title") });
    for (const link of [false, true]) {
      space.says = { offered: true, link, hosted: 0 };
      render(<SettingsDialog onClose={vi.fn()} />);
      expect(listed()).toBeTruthy();
      cleanup();
    }
  });

  it("folds navigation into a single-column back toggle on narrow windows and returns to the page on pick", () => {
    render(<SettingsDialog onClose={vi.fn()} />);

    const layout = document.querySelector('[data-slot="settings-dialog-layout"]');
    const nav = document.querySelector('[data-slot="settings-dialog-nav"]');
    const page = document.querySelector('[data-slot="settings-dialog-page"]');
    expect(layout?.getAttribute("data-narrow-nav")).toBe("closed");
    expect(nav?.className).toContain("hidden");
    expect(nav?.className).toContain("sm:flex");
    expect(page?.className).toContain("flex");

    fireEvent.click(screen.getByRole("button", { name: t("settings.dialog.title") }));
    expect(layout?.getAttribute("data-narrow-nav")).toBe("open");
    expect(nav?.className).not.toContain("hidden");
    expect(page?.className).toContain("hidden");

    fireEvent.click(screen.getByRole("tab", { name: t("settings.nav.phone") }));
    expect(layout?.getAttribute("data-narrow-nav")).toBe("closed");
    expect(screen.getByText("Mobile page body")).toBeTruthy();
  });

  it("opens Automatic account recovery inside Accounts and forwards server/provider deep links", async () => {
    render(
      <SettingsDialog
        onClose={vi.fn()}
        initialPage="accounts"
        initialTarget={{ server: "work-server", provider: "codex" }}
      />,
    );
    await waitFor(()=>expect(rule()?.textContent).toContain("work-server"));
    expect(providerRow("codex").contains(rule())).toBe(true);
    cleanup();

    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(
      t("settings.dialog.search.placeholder"),
    );
    fireEvent.change(input, {
      target: { value: t("settings.recovery.title") },
    });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(()=>expect(rule()?.contains(document.activeElement)).toBe(true));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows registered SSH hosts on Servers even when Backends is hidden", () => {
    backendsShown.value = false;
    render(<SettingsDialog onClose={vi.fn()} initialPage="servers" />);

    expect(
      screen.getByRole("heading", { level: 3, name: t("ssh.hosts.title") }),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: t("common.addSshHost") }),
    ).toBeTruthy();
  });

  it("finds Servers when searching for SSH, port forwarding, or Add SSH host", () => {
    backendsShown.value = false;
    for (const query of [
      "SSH",
      t("settings.nav.keyword.portForwarding"),
      t("common.addSshHost"),
    ]) {
      render(<SettingsDialog onClose={vi.fn()} />);
      const input = screen.getByPlaceholderText(
        t("settings.dialog.search.placeholder"),
      );
      fireEvent.change(input, { target: { value: query } });
      fireEvent.keyDown(input, { key: "Enter" });
      expect(
        screen.getByRole("tab", {
          name: t("settings.nav.servers"),
          selected: true,
        }),
      ).toBeTruthy();
      expect(
        screen.getByRole("button", { name: t("common.addSshHost") }),
      ).toBeTruthy();
      cleanup();
    }
  });
});

it.each(["accounts","providers","agentTooling","plugins","usage"] as const)("opens and scrolls to the old %s destination", (initialPage) => {
  const scrollIntoView = vi.fn();
  HTMLElement.prototype.scrollIntoView = scrollIntoView;
  try {
    render(<SettingsDialog initialPage={initialPage} onClose={vi.fn()} />);
    const target = document.querySelector<HTMLElement>(`[data-section="${initialPage}"]`)!;
    expect(target).toBeTruthy();
    if (initialPage === "accounts" || initialPage === "providers") expect(target.tagName).not.toBe("DETAILS");
    else expect(target.hasAttribute("open")).toBe(true);
    expect(scrollIntoView.mock.contexts.some(element => target.contains(element as Node))).toBe(true);
  } finally {
    Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  }
});

it("keeps the linked provider when another section opens and loads trusted folders only on demand", async () => {
  useStore.setState({ accounts: [{ id: "desk", provider: "claude", name: "Desk", dir: "/tmp/desk" }] });
  render(<SettingsDialog initialPage="accounts" initialTarget={{ provider: "claude" }} onClose={vi.fn()} />);
  await waitFor(() => expect(rule()).toBeTruthy());
  expect(reads.trust).not.toHaveBeenCalled();
  expect(reads.home).toHaveBeenCalledOnce();
  const linked = "claude";
  const observed = () =>
    reads.get.mock.calls.filter(([, provider, , options]) => provider === linked && options?.observeLogins);
  expect(observed()).toHaveLength(1);
  fireEvent.click(screen.getByText(t("settings.stats.title")));
  await waitFor(() => expect(document.querySelector("[data-section=usage]")?.hasAttribute("open")).toBe(true));
  expect(providerRow("claude").open).toBe(true);
  fireEvent.click(screen.getByText(t("settings.trustedFolders.title")));
  await waitFor(() => expect(reads.trust).toHaveBeenCalled());
  expect(observed()).toHaveLength(1);
});
it("opens Details for the provider named in a CLI link", async () => {
  render(<SettingsDialog initialPage="providers" initialTarget={{ provider: "codex" }} onClose={vi.fn()} />);
  await waitFor(() =>
    expect(providerRow("codex").querySelector("details[data-provider-details]")?.hasAttribute("open")).toBe(true),
  );
  expect(providerRow("claude").open).toBe(false);
});
it("selects a server, reports failed registries and ignores late local answers", async () => {
  let resolve!: (value: unknown) => void;
  const held = new Promise((r) => {
    resolve = r;
  });
  reads.get.mockImplementation((profileId) => (profileId === "local" ? held : Promise.reject(new Error("offline"))));
  render(<SettingsDialog initialPage="agents" onClose={vi.fn()} />);
  HTMLElement.prototype.scrollIntoView = vi.fn();
  const select = await screen.findByRole("combobox", { name: t("settings.recovery.server") });
  fireEvent.keyDown(select, { key: "ArrowDown" });
  fireEvent.click(await screen.findByRole("option", { name: "work-server" }));
  const message = t("settings.agents.offline", { computer: "work-server" });
  await screen.findByText(message);
  resolve({ profiles: [], providerId: "claude", policy: null, routeAuthority: { profileId: "local" } });
  await waitFor(() => expect(installationHasNoRows()).toBe(true));
  expect(screen.getByText(t("settings.general.defaultAgentPane.title"))).toBeTruthy();
  expect(screen.getByText(message)).toBeTruthy();
  reads.get.mockImplementation(async (profileId, providerId) => ({
    providerId, profiles: [], policy: null, routeAuthority: { profileId }, agentRan: null,
  }));
  fireEvent.click(screen.getByRole("button", { name: t("settings.backends.remove.tryAgain") }));
  await waitFor(() => expect(providerRow("codex")).toBeTruthy());
  await waitFor(() => expect(screen.queryByText(message)).toBeNull());
  Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  function installationHasNoRows() {
    return document.querySelector("section[data-provider]") === null;
  }
});

it.each([
  ["settings.agents.installed", "[data-part=installed]"],
  ["settings.nav.keyword.agentPane", "[data-part=pane]"],
  ["settings.nav.keyword.permissionPrompts", "[data-part=permissions]"],
  ["settings.nav.keyword.activeAccount", "[data-part=next]"],
  ["settings.accounts.add", "[data-part=add]"],
  ["settings.recovery.continueAfterReset", "[data-part=reset]"],
  ["settings.accounts.rename", "[data-part=actions]"],
  ["settings.nav.keyword.otherAgents", "[data-install-agents]"],
  ["settings.providers.rawFiles.title", "[data-provider-details]"],
  ["settings.agentTooling.title", "[data-section=agentTooling]"],
  ["common.plugin", "[data-section=plugins]"],
  ["settings.nav.keyword.extensions", "[data-section=plugins]"],
  ["settings.nav.keyword.pluginCatalog", "[data-section=plugins]"],
  ["settings.stats.title", "[data-section=usage]"],
])("takes the %s search hit to its real control", async (key, selector) => {
  useStore.setState({ accounts: [{ id: "desk", provider: "claude", name: "Desk", dir: "/tmp/desk" }] });
  render(<SettingsDialog onClose={vi.fn()} />);
  const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
  fireEvent.change(input, { target: { value: t(key) } });
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(document.activeElement?.closest(selector)).toBeTruthy());
  expect(document.activeElement?.closest("details:not([open])")).toBeNull();
});

it("keeps matching section labels on a server and explains where its launch defaults are set", async () => {
  render(<SettingsDialog initialPage="accounts" initialTarget={{ server: "work-server", provider: "codex" }} onClose={vi.fn()} />);
  const heading = screen.getByRole("heading", { name: t("settings.agents.new") });
  const installed = await screen.findByRole("heading", { name: t("settings.agents.installed") });
  expect(installed.className).toBe(heading.className);
  const picker = screen.getByRole("combobox", { name: t("settings.recovery.server") });
  expect(installed.closest("[data-part=installed]")?.contains(picker)).toBe(true);
  expect(await screen.findByText(t("settings.agents.remoteDefaults", { computer: "work-server" }))).toBeTruthy();
  expect(document.querySelector("[data-part=permissions]")).toBeNull();
});

it.each([
  ["settings.agents.permissions", "[data-part=permissions]"],
  ["settings.accounts.add", "[data-part=add]"],
  ["settings.providers.rawFiles.title", "[data-provider-details]"],
  ["update", "[data-provider=codex] [data-provider-details]"],
])("returns from a selected server to the local %s destination", async (key, selector) => {
  const view = render(<SettingsDialog initialPage="agents" onClose={vi.fn()} />);
  HTMLElement.prototype.scrollIntoView = vi.fn();
  const select = await screen.findByRole("combobox", { name: t("settings.recovery.server") });
  fireEvent.keyDown(select, { key: "ArrowDown" });
  fireEvent.click(await screen.findByRole("option", { name: "work-server" }));
  await screen.findByText(t("settings.agents.remoteDefaults", { computer: "work-server" }));
  if (key === "update") {
    fireEvent.click(screen.getByText(t("settings.stats.title")));
    await waitFor(() => expect(document.querySelector("[data-section=usage]")?.hasAttribute("open")).toBe(true));
    expect(select.textContent).toContain("work-server");
    view.rerender(<SettingsDialog initialPage="providers" initialTarget={{ provider: "codex" }} onClose={vi.fn()} />);
    await waitFor(() => expect(document.querySelector(selector)?.hasAttribute("open")).toBe(true));
  } else {
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    fireEvent.change(input, { target: { value: t(key) } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(document.activeElement?.closest(selector)).toBeTruthy());
  }
  expect(document.querySelector(selector)?.closest("details:not([open])")).toBeNull();
  expect(select.textContent).toContain(t("common.backend.thisComputer"));
  Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
});

it("keeps Plugins collapsed on Agents until opened, and expands it for openSettingsPage('plugins')", async () => {
  render(<SettingsDialog initialPage="agents" onClose={vi.fn()} />);
  const pluginsDisclosure = document.querySelector<HTMLDetailsElement>('[data-section="plugins"]')!;
  expect(pluginsDisclosure).toBeTruthy();
  expect(pluginsDisclosure.open).toBe(false);
  expect(reads.plugins).not.toHaveBeenCalled();

  fireEvent.click(pluginsDisclosure.querySelector("summary")!);
  await waitFor(() => expect(reads.plugins).toHaveBeenCalledOnce());
  expect(screen.getByPlaceholderText(t("sidebar.plugins.search"))).toBeTruthy();
  cleanup();
  resetPluginViewCatalogForTests();
  reads.plugins.mockClear();

  const opened = vi.fn();
  const stop = onOpenSettings(opened);
  openSettingsPage("plugins");
  stop();
  expect(opened).toHaveBeenCalledWith("plugins", undefined);

  render(<SettingsDialog initialPage={opened.mock.calls[0][0] as PageId} onClose={vi.fn()} />);
  expect(screen.getByRole("tab", { name: t("common.agent"), selected: true })).toBeTruthy();
  expect(document.querySelector<HTMLDetailsElement>('[data-section="plugins"]')?.open).toBe(true);
  await waitFor(() => expect(reads.plugins).toHaveBeenCalledOnce());
});

it("finds the Dictation speech model setting by keyword and focuses it in Appearance & language", () => {
  Object.assign(globalThis, { __TAURI_INTERNALS__: { invoke: vi.fn().mockResolvedValue(null) } });
  try {
    render(<SettingsDialog initialPage="storage" onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    const title = t("settings.general.dictation.model.title");
    fireEvent.change(input, { target: { value: title } });
    const result = screen.getByRole("button", { name: title });
    fireEvent.click(result);
    expect(screen.getByRole("tab", { name: t("settings.nav.appearance"), selected: true })).toBeTruthy();
    expect(document.activeElement?.getAttribute("data-setting")).toBe(title);
  } finally {
    Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
  }
});
