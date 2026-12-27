// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import type { TeamFlowsActions, TeamFlowsSnapshot } from "@/lib/team/flows/flowsModel";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { StartCurrentBackend } from "@/components/agents/StartCurrentBackend";
import { ServerPhones } from "./ServerPhones";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import type { PageId } from "./settingsNav";
import { useStore } from "@/store";

vi.mock("@/components/settings/AccountsPage", () => ({
  AccountsPage: () => <div>Accounts</div>,
}));

vi.mock("@/components/settings/AccountRecoverySettings", () => ({
  AccountRecoverySettings: ({
    initialBackendId,
    initialProvider,
  }: {
    initialBackendId?: string;
    initialProvider?: string;
  }) => (
    <div data-testid="account-recovery">
      {initialBackendId ?? ""}:{initialProvider ?? ""}
    </div>
  ),
}));

vi.mock("@/components/settings/GeneralPage", async (load) => ({
  ...await load<typeof import("./GeneralPage")>(),
  AgentSettings: () => <div>Agent settings</div>,
}));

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
  personal: undefined as { offered: boolean; on: boolean } | undefined,
  look: vi.fn(),
  lookPersonal: vi.fn(),
}));
vi.mock("@/lib/team/teamSpace", () => ({ teamSpace: { look: space.look } }));
vi.mock("@/lib/team/personalSpace", () => ({ personalSpace: { look: space.lookPersonal } }));
vi.mock("@/components/team/TeamSpaceRoot", () => ({
  useTeamSpace: () => space.says,
  usePersonalSpace: () => space.personal,
  useChannelsTabShown: () => false,
}));

afterEach(() => {
  cleanup();
  backendsShown.value = true;
  space.says = undefined;
  space.personal = undefined;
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

  it.each(LANGUAGES)("names the page with the personal switch as team availability changes in $id", async ({ id }) => {
    await ensureLangLoaded(id);
    setLang(id);
    space.personal = { offered: true, on: false };
    const notice = () => <TeamNoticeText notice={{ reason: "hosting.personal_off" }} />;
    const view = render(notice());
    expect.soft(view.container.textContent).toContain(t("settings.nav.appearance"));
    space.says = { offered: true, link: false, hosted: 0 };
    view.rerender(notice());
    expect.soft(view.container.textContent).toContain(t("team.flows.settings.title"));
    space.personal = { offered: false, on: false };
    view.rerender(notice());
    expect(view.container.textContent).not.toContain(t("settings.dialog.title"));
  });
});

describe("SettingsDialog", () => {
  it("opens on appearance and language without reading accounts", () => {
    // 첫 방문 랜딩은 가장 단순한 페이지여야 한다(철학 불변조건 11: 간결한
    // 기본값). Accounts는 설정 중 가장 복잡한 표면이라 기본 랜딩으로 부적합.
    render(<SettingsDialog onClose={vi.fn()} />);

    expect(screen.getByText(t("settings.general.language.title"))).toBeTruthy();
    expect(screen.queryByText("Accounts")).toBeNull();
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

    expect(screen.getByText("Accounts")).toBeTruthy();
  });

  it("keeps its page when Settings is asked for again without one, as by ⌘,", () => {
    const { rerender } = render(<SettingsDialog onClose={vi.fn()} initialPage="accounts" />);
    rerender(<SettingsDialog onClose={vi.fn()} />);
    expect(screen.getByText("Accounts")).toBeTruthy();
    rerender(<SettingsDialog onClose={vi.fn()} initialPage="appearance" />);
    expect(screen.queryByText("Accounts")).toBeNull();
  });

  it("finds folded settings from Basic and opens the matching section only on Enter", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    expect(screen.getByRole("tab", { name: t("settings.nav.phone") })).toBeTruthy();
    fireEvent.change(input, { target: { value: t("settings.accounts.rename") } });
    expect(screen.queryByText("Accounts")).toBeNull();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getByText("Accounts").closest("details")?.open).toBe(true);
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

  it("explains a Beta-only match without changing the user's mode", () => {
    render(<SettingsDialog onClose={vi.fn()} />);
    const input = screen.getByPlaceholderText(t("settings.dialog.search.placeholder"));
    const label = t("settings.terminal.finalResponseOnly.title");
    fireEvent.change(input, { target: { value: label } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getByText(t("settings.nav.beta", { label }))).toBeTruthy();
    const title = t("settings.general.interfaceMode.title");
    fireEvent.click(screen.getByRole("button", { name: title }));
    expect(document.activeElement?.getAttribute("data-setting")).toBe(title);
    expect(useStore.getState().uiPrefs.interfaceMode).not.toBe("pro");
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

    space.personal = { offered: true, on: false };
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
        <div data-testid="notice"><TeamNoticeText notice={{ reason: "hosting.personal_off" }} /></div>
        <SettingsDialog onClose={vi.fn()} initialPage="workspaces" />
      </TeamFlowsProvider>,
    );
    expect(screen.getByRole("heading", { name: workspaces })).toBeTruthy();
    expect(screen.getByRole("switch", { name: t("team.personal.channelsTab") })).toBeTruthy();
    expect(screen.getByTestId("notice").textContent).toContain(workspaces);
    expect(screen.getByText(t("team.flows.settings.empty"))).toBeTruthy();
  });

  it("asks for team chat's switch as it opens, since an offer from the CLI tells no window", () => {
    space.look.mockClear();
    space.lookPersonal.mockClear();
    const { rerender } = render(<SettingsDialog onClose={vi.fn()} />);
    rerender(<SettingsDialog onClose={vi.fn()} />);
    expect(space.look).toHaveBeenCalledTimes(1);
    // And the personal workspace's, which a backend may have begun to offer since.
    expect(space.lookPersonal).toHaveBeenCalledTimes(1);
  });

  it("keeps the personal switch without listing a team page when no team is offered", () => {
    const listed = () => screen.queryByRole("tab", { name: t("team.flows.settings.title") });
    for (const on of [false, true]) {
      space.personal = { offered: true, on };
      render(<SettingsDialog onClose={vi.fn()} />);
      expect(listed()).toBeNull();
      expect(screen.getByRole("switch", { name: t("team.personal.channelsTab") })).toBeTruthy();
      cleanup();
    }
    // A backend from before it, or one that hasn't said yet: nothing to turn.
    for (const personal of [{ offered: false, on: false }, undefined]) {
      space.personal = personal;
      render(<SettingsDialog onClose={vi.fn()} />);
      expect(listed()).toBeNull();
      cleanup();
    }
  });

  it("lists Phone in Basic and finds pairing under the former Mobile name", () => {
    const held = useStore.getState().uiPrefs;
    try {
      useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" } }));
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
    } finally {
      useStore.setState({ uiPrefs: held });
    }
  });

  it("lists Workspaces wherever team chat is offered, on or off, in Basic too", () => {
    const listed = () => screen.queryByRole("tab", { name: t("team.flows.settings.title") });
    const held = useStore.getState().uiPrefs;
    try {
      for (const interfaceMode of ["basic", "pro"] as const) {
        useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode } }));
        for (const link of [false, true]) {
          space.says = { offered: true, link, hosted: 0 };
          render(<SettingsDialog onClose={vi.fn()} />);
          expect(listed()).toBeTruthy();
          cleanup();
        }
      }
    } finally {
      useStore.setState({ uiPrefs: held });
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

  it("opens Automatic account recovery inside Accounts in Basic mode and forwards server/provider deep links", () => {
    const held = useStore.getState().uiPrefs;
    try {
      useStore.setState((state) => ({
        uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" },
      }));
      render(
        <SettingsDialog
          onClose={vi.fn()}
          initialPage="accounts"
          initialServer="work-server"
          initialProvider="codex"
        />,
      );
      expect(screen.getByTestId("account-recovery").textContent).toBe(
        "work-server:codex",
      );
      cleanup();

      render(<SettingsDialog onClose={vi.fn()} />);
      const input = screen.getByPlaceholderText(
        t("settings.dialog.search.placeholder"),
      );
      fireEvent.change(input, {
        target: { value: t("settings.recovery.title") },
      });
      fireEvent.keyDown(input, { key: "Enter" });
      expect(screen.getByTestId("account-recovery")).toBeTruthy();
      expect(
        screen.queryByText(
          t("settings.nav.beta", { label: t("settings.recovery.title") }),
        ),
      ).toBeNull();
    } finally {
      useStore.setState({ uiPrefs: held });
    }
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
