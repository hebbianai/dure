// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { cloneElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { focusByKeyboard } from "@/test/keyboardFocus";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  message: vi.fn(),
  open: vi.fn(),
}));
vi.mock("@/lib/workspace/dock", () => ({
  openAgentPanelOnDesktop: vi.fn(),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
  useAvailableProviders: () => ["claude", "codex"],
}));

import { panePinKey } from "@/lib/workspace/pane/panePin";
import {
  OpenSpaceRow,
  type SpaceMenuHandlers,
  type SpaceRowView,
} from "@/components/spaces/SpacesRows";
import {
  clearSpacesPaneHover,
  getSpacesPaneHover,
  spacesPaneHoverKey,
} from "@/lib/spaces/spacesPaneHover";
import { useStore } from "@/store";

afterEach(() => {
  cleanup();
  clearSpacesPaneHover();
  useStore.setState({ focusCtx: null, sessionActivity: {}, sessionTitle: {} });
  vi.clearAllMocks();
});

describe("OpenSpaceRow managed promotion", () => {
  const space = {
    key: "term:standalone-1",
    desktopId: "desktop-1",
    desktopName: "One",
    kind: "term",
    title: "Codex",
    detail: "로컬 · /repo",
    detailSource: "location",
    cwd: "/repo",
    projectId: undefined,
    projectName: "repo",
    relativePath: "/repo",
    branch: undefined,
    hostId: undefined,
    hostLabel: "로컬",
    hostBuild: "0.1.1+current",
    provider: "codex",
    managedPromotion: "eligible",
    displayState: "waiting",
    unread: false,
    agentId: undefined,
    activityAt: undefined,
  } satisfies SpaceRowView;

  function handlers(
    onPromoteManaged = vi.fn(),
  ): SpaceMenuHandlers {
    return {
      onViewDiff: vi.fn(),
      onMoveToDesktop: vi.fn(),
      onMoveToNewDesktop: vi.fn(),
      onPromoteManaged,
      onSwitchAccount: vi.fn(),
      onClose: vi.fn(),
    };
  }

  function row(
    menuHandlers: SpaceMenuHandlers,
    nextSpace: SpaceRowView = space,
    onSpaceClick = vi.fn(),
  ) {
    return (
      <OpenSpaceRow
        space={nextSpace}
        canViewDiff={false}
        pickedRun={undefined}
        isContextTarget={false}
        selectionCount={1}
        promotionEligibleCount={
          nextSpace.managedPromotion === "eligible" ? 1 : 0
        }
        promotionDeferredCount={
          nextSpace.managedPromotion !== "hidden" &&
          nextSpace.managedPromotion !== "eligible"
            ? 1
            : 0
        }
        promotionBusy={false}
        onSpaceClick={onSpaceClick}
        onContextMenuOpenChange={vi.fn()}
        onRowDragStart={vi.fn()}
        onRowDragEnd={vi.fn()}
        menuHandlers={menuHandlers}
      />
    );
  }

  const reporting = {
    ...space,
    programStatusKind: "permission",
    programStatusApp: "codex",
    programStatusMessage: "Run cargo test?",
  } satisfies SpaceRowView;
  const permissionBadge = () =>
    screen.queryByRole("button", { name: t("agents.programStatus.permission") });

  function hoveredDescription(badge: HTMLElement) {
    fireEvent.pointerMove(badge, { pointerType: "mouse" });
    act(() => vi.advanceTimersByTime(100));
    return screen
      .getByRole("tooltip")
      .querySelector("[data-slot='tooltip-description']")?.textContent;
  }

  it("repeats a program's waiting report on the title line with its author", () => {
    vi.useFakeTimers();
    try {
      render(row(handlers(), reporting));
      const badge = permissionBadge();
      expect(badge?.closest("[data-row-line]")?.getAttribute("data-row-line")).toBe("title");
      expect(hoveredDescription(badge as HTMLElement)).toBe(
        t("agents.programStatus.messageFromApp", {
          app: "codex",
          message: "Run cargo test?",
        }),
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("goes to the waiting pane when its report is clicked", () => {
    const onSpaceClick = vi.fn();
    render(row(handlers(), reporting, onSpaceClick));
    fireEvent.click(permissionBadge() as HTMLElement);
    expect(onSpaceClick).toHaveBeenCalledWith(
      expect.anything(),
      reporting.key,
      reporting.desktopId,
    );
  });

  it("redraws when only the program's report changes, and clears with it", () => {
    vi.useFakeTimers();
    try {
      const first = row(handlers(), reporting);
      const { rerender } = render(first);
      rerender(
        cloneElement(first, {
          space: { ...reporting, programStatusMessage: "Run pnpm lint?" },
        }),
      );
      expect(hoveredDescription(permissionBadge() as HTMLElement)).toBe(
        t("agents.programStatus.messageFromApp", {
          app: "codex",
          message: "Run pnpm lint?",
        }),
      );
      rerender(cloneElement(first, { space }));
      expect(permissionBadge()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });


  it("pins the exact tool pane from the keyboard menu", async () => {
    useStore.setState({pinnedPanes:{}});
    const { container } = render(row(handlers(), { ...space, key: "composite", panelId: "browser:main",
      kind: "tool", component: "browser", provider: null, managedPromotion: "hidden" }));
    fireEvent.keyDown(container.querySelector("button")!, { key: "ContextMenu" });
    fireEvent.click(await screen.findByRole("menuitem", {name: t("workspace.paneMenu.pin")}));
    expect(useStore.getState().pinnedPanes).toEqual({ [panePinKey(space.desktopId, "browser:main")]: true });
  });

  it("opens Move and Close on an agent pane from the keyboard", async () => {
    const actions = handlers();
    render(row(actions, { ...space, kind: "agent", agentId: "a", managedPromotion: "hidden" }));
    fireEvent.keyDown(screen.getByText(space.title), { key: "F10", shiftKey: true });
    const close = await screen.findByRole("menuitem", { name: t("common.closePane") });
    expect(screen.getAllByRole("menuitem")).toHaveLength(2);
    fireEvent.click(close);
    expect(actions.onClose).toHaveBeenCalledWith(space.key);
  });

  it("keeps the project, branch and host together and wraps at field boundaries", () => {
    render(row(handlers(), { ...space, projectId: "p", projectName: "Dure", branch: "release", hostId: "remote", hostLabel: "server" }));
    expect(screen.getByText("Dure").parentElement?.classList.contains("flex-wrap")).toBe(true);
    expect(screen.getByText(/release/).classList.contains("font-mono")).toBe(true);
    expect(screen.getByText(/server/)).toBeTruthy();
  });

  it.each(["keyboard", "pointer"])("reveals a long name and all metadata by %s", (input) => {
    const title = "A pane with a name too long to fit in the sidebar";
    const branch = "refs/heads/feature/long-name";
    const hostLabel = "remote-development-machine";
    render(row(handlers(), { ...space, title, branch, hostId: "remote", hostLabel }));
    const target = screen.getByText(title).closest("button")!;
    vi.useFakeTimers();
    try {
      if (input === "keyboard") focusByKeyboard(target);
      else fireEvent.pointerMove(target, { pointerType: "mouse" });
      act(() => vi.advanceTimersByTime(100));
      const full = screen.getByRole("tooltip").textContent;
      for (const value of [title, space.cwd, branch, hostLabel]) expect(full).toContain(value);
    } finally {
      vi.useRealTimers();
    }
  });

  it("omits the local computer and keeps separators outside wrapped fields", () => {
    render(row(handlers(), { ...space, branch: "review" }));
    const line = document.querySelector("[data-slot=space-row-info]")!;
    expect([...line.children].map(field => field.textContent)).toEqual(["/repo", "review"]);
    expect(line.lastElementChild?.classList.contains("font-mono")).toBe(true);
  });

  it("hides an ineligible shield until the row is hovered, keeping its slot", () => {
    render(
      row(handlers(), {
        ...space,
        managedPromotion: "working",
        displayState: "working",
      }),
    );
    const shield = screen.getByLabelText(
      "에이전트가 작업을 마치면 관리 세션으로 전환할 수 있습니다.",
    );
    // 자리는 남기고(레이아웃 불변) 평소에는 그리지 않는다 — 행 호버에서만.
    expect(shield.className).toContain("disabled:opacity-0");
    expect(shield.className).toContain(
      "group-hover/space-row:disabled:opacity-40",
    );
  });

  it("keeps an eligible shield always visible", () => {
    render(row(handlers()));
    const shield = screen.getByLabelText("관리 세션으로 전환");
    expect(shield.className).not.toContain("disabled:opacity-0");
  });

  it("shows an always-visible direct action and routes it without navigating", async () => {
    useStore.setState({ accounts: [], activeAccounts: {} });
    const onPromoteManaged = vi.fn();
    render(row(handlers(onPromoteManaged)));

    const promotion = screen.getByLabelText("관리 세션으로 전환");
    expect(promotion.getAttribute("title")).toBeNull();
    expect(promotion.getAttribute("data-slot")).toBe("tooltip-trigger");
    focusByKeyboard(promotion);
    expect(
      (await screen.findByText("관리 세션으로 전환")).getAttribute(
        "data-slot",
      ),
    ).toBe("tooltip-label");
    expect(
      (
        await screen.findByText(
          "Dure를 닫거나 다시 시작해도 세션이 계속 실행됩니다.",
        )
      ).getAttribute("data-slot"),
    ).toBe("tooltip-description");
    fireEvent.click(promotion);
    expect(onPromoteManaged).toHaveBeenCalledWith(space.key);
  });

  it("publishes its pane identity and clears hover on leave and unmount", () => {
    useStore.setState({ accounts: [], activeAccounts: {} });
    const { container, unmount } = render(row(handlers()));
    const target = container.querySelector(`[data-space-key="${space.key}"]`);
    expect(target).toBeTruthy();
    fireEvent.pointerEnter(target as Element);
    expect(getSpacesPaneHover()).toBe(
      spacesPaneHoverKey(space.desktopId, space.key),
    );

    fireEvent.pointerLeave(target as Element);
    expect(getSpacesPaneHover()).toBeNull();

    fireEvent.pointerEnter(target as Element);
    unmount();
    expect(getSpacesPaneHover()).toBeNull();
  });

  it("marks the focused pane row with the selected tint, background only, and moves it with focus", () => {
    const secondSpace = { ...space, key: "term:standalone-2" };
    useStore.setState({
      activeSpaceId: space.desktopId,
      focusCtx: {
        key: space.key,
        cwd: "/repo",
        source: "local",
        label: "repo",
      },
    });
    const { container } = render(
      <>
        {row(handlers())}
        {row(handlers(), secondSpace)}
      </>,
    );
    const first = container.querySelector(`[data-space-key="${space.key}"]`);
    const second = container.querySelector(
      `[data-space-key="${secondSpace.key}"]`,
    );

    expect(first?.classList.contains("hover:bg-glass-tint-selected")).toBe(true);
    expect(first?.classList.contains("hover:inset-ring-1")).toBe(false);
    expect(first?.classList.contains("bg-glass-tint-selected")).toBe(true);
    expect(first?.classList.contains("focus-visible:inset-ring-1")).toBe(true);
    expect(first?.hasAttribute("data-pane-focused")).toBe(true);
    expect(second?.classList.contains("bg-glass-tint-selected")).toBe(false);

    act(() => {
      useStore.setState({
        focusCtx: {
          key: secondSpace.key,
          cwd: "/repo",
          source: "local",
          label: "repo",
        },
      });
    });

    expect(first?.classList.contains("bg-glass-tint-selected")).toBe(false);
    expect(first?.hasAttribute("data-pane-focused")).toBe(false);
    expect(second?.classList.contains("bg-glass-tint-selected")).toBe(true);
    expect(second?.hasAttribute("data-pane-focused")).toBe(true);
  });

  it("dims only the source row for the lifetime of a pane drag", () => {
    const { container } = render(row(handlers()));
    const target = container.querySelector(`[data-space-key="${space.key}"]`);
    expect(target).toBeTruthy();

    fireEvent.dragStart(target as Element, {
      dataTransfer: { setData: vi.fn(), effectAllowed: "none" },
    });
    expect(target?.hasAttribute("data-pane-dragging")).toBe(true);
    expect(target?.classList.contains("opacity-55")).toBe(true);

    fireEvent.dragEnd(target as Element);
    expect(target?.hasAttribute("data-pane-dragging")).toBe(false);
    expect(target?.classList.contains("opacity-55")).toBe(false);
  });

  it("adds View changes to an open menu when its answer arrives, keeping keyboard focus where it is", async () => {
    const menuHandlers = handlers();
    const { container, rerender } = render(row(menuHandlers));
    fireEvent.contextMenu(
      container.querySelector(`[data-space-key="${space.key}"]`) as Element,
    );
    // An SSH Host's answer is asked for when the menu opens; until it comes,
    // the menu holds its other items and nothing stands in for the entry.
    const items = await screen.findAllByRole("menuitem");
    expect(
      screen.queryByRole("menuitem", { name: t("spaces.actions.viewDiff") }),
    ).toBeNull();
    const focused = items[items.length - 1];
    const focusedLabel = focused.textContent;
    focusByKeyboard(focused);

    rerender(cloneElement(row(menuHandlers), { canViewDiff: true }));

    const viewDiff = await screen.findByRole("menuitem", {
      name: t("spaces.actions.viewDiff"),
    });
    expect(screen.getAllByRole("menuitem")).toHaveLength(items.length + 1);
    expect(document.activeElement).toBe(focused);
    expect(focused.isConnected).toBe(true);
    expect(focused.textContent).toBe(focusedLabel);
    fireEvent.click(viewDiff);
    await waitFor(() =>
      expect(menuHandlers.onViewDiff).toHaveBeenCalledWith(space.key),
    );
  });

  it.each(["terminal", "agent"])("opens a move submenu and routes the %s pane to the chosen desktop", async kind => {
    const prevDesktops = useStore.getState().desktops;
    useStore.setState({
      desktops: [
        { id: "desktop-1", name: "One" },
        { id: "desktop-2", name: "Two" },
      ],
    } as never);
    try {
      const menuHandlers = handlers();
      const { container } = render(row(menuHandlers, kind === "agent"
        ? { ...space, kind: "agent", agentId: "a", managedPromotion: "hidden" } : space));
      if (kind === "agent") fireEvent.keyDown(screen.getByText(space.title), { key: "F10", shiftKey: true });
      else fireEvent.contextMenu(
        container.querySelector(`[data-space-key="${space.key}"]`) as Element,
      );
      const subTrigger = await screen.findByRole("menuitem", {
        name: "Space로 이동",
      });
      subTrigger.focus();
      fireEvent.keyDown(subTrigger, { key: "ArrowRight" });
      const destination = await screen.findByRole("menuitem", { name: "Two" });
      if (kind === "agent") fireEvent.keyDown(destination, { key: "Enter" });
      else fireEvent.click(destination);
      await waitFor(() =>
        expect(menuHandlers.onMoveToDesktop).toHaveBeenCalledWith(
          space.key,
          "desktop-2",
        ),
      );
      // 현재 데스크탑은 이동 대상이 아니다.
      expect(screen.queryByRole("menuitem", { name: "One" })).toBeNull();
    } finally {
      useStore.setState({ desktops: prevDesktops } as never);
    }
  });

  it("keeps a working pane visible but disabled with the defer reason", () => {
    useStore.setState({ accounts: [], activeAccounts: {} });
    render(
      row(handlers(), {
        ...space,
        managedPromotion: "working",
        displayState: "working",
      }),
    );

    expect(
      screen.getByLabelText(
        "에이전트가 작업을 마치면 관리 세션으로 전환할 수 있습니다.",
      ),
    ).toHaveProperty("disabled", true);
  });
});
