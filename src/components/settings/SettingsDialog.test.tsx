// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import type { TeamFlowsActions, TeamFlowsSnapshot } from "@/lib/team/flows/flowsModel";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

vi.mock("@/components/settings/AccountsPage", () => ({
  AccountsPage: () => <div>Accounts</div>,
}));

vi.mock("@/components/settings/GeneralPage", () => ({
  GeneralPage: () => <div>General page body</div>,
}));

vi.mock("@/components/settings/MobileConnectivityPage", () => ({
  MobileConnectivityPage: () => <div>Mobile page body</div>,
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
  space.says = undefined;
  space.personal = undefined;
});

describe("SettingsDialog", () => {
  it("opens on the General page by default, not Accounts", () => {
    // 첫 방문 랜딩은 가장 단순한 페이지여야 한다(철학 불변조건 11: 간결한
    // 기본값). Accounts는 설정 중 가장 복잡한 표면이라 기본 랜딩으로 부적합.
    render(<SettingsDialog onClose={vi.fn()} />);

    expect(screen.getByText("General page body")).toBeTruthy();
    expect(screen.queryByText("Accounts")).toBeNull();
  });

  it("still honors an explicit initialPage", () => {
    render(<SettingsDialog onClose={vi.fn()} initialPage="accounts" />);

    expect(screen.getByText("Accounts")).toBeTruthy();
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
    expect(screen.getByRole("tab", { name: t("settings.common.general") })).toBeTruthy();
    expect(screen.queryByRole("tab", { name: workspaces })).toBeNull();
    cleanup();

    // Opened on it without the source, Settings lands where it always does.
    render(<SettingsDialog onClose={vi.fn()} initialPage="workspaces" />);
    expect(screen.getByText("General page body")).toBeTruthy();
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

  it("lists Workspaces where the backend has the personal workspace's switch, without team chat", () => {
    const listed = () => screen.queryByRole("tab", { name: t("team.flows.settings.title") });
    for (const on of [false, true]) {
      space.personal = { offered: true, on };
      render(<SettingsDialog onClose={vi.fn()} />);
      expect(listed()).toBeTruthy();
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

  it("lists Mobile in Basic and its search finds it, so a new person can pair a phone", () => {
    const held = useStore.getState().uiPrefs;
    try {
      useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" } }));
      render(<SettingsDialog onClose={vi.fn()} />);
      const mobile = t("settings.mobilePairing.title");
      expect(screen.getByRole("tab", { name: mobile })).toBeTruthy();
      // The rest of Basic's folding is unchanged.
      expect(screen.queryByRole("tab", { name: t("common.terminal") })).toBeNull();

      fireEvent.change(screen.getByPlaceholderText(t("settings.dialog.search.placeholder")), {
        target: { value: mobile },
      });
      expect(screen.getByRole("tab", { name: mobile })).toBeTruthy();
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
});
