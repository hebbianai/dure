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
import type { Agent } from "@/types";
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

const providerHistoryMocks = vi.hoisted(() => ({
  loadRecord: vi.fn(),
  loadDetails: vi.fn(),
}));

vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
  loadProviderConversationRecord: providerHistoryMocks.loadRecord,
  loadProviderConversationDetails: providerHistoryMocks.loadDetails,
}));

import { panePinKey } from "@/lib/workspace/pane/panePin";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
  OpenSpaceRow,
  UnopenedAgentRow,
  type SpaceMenuHandlers,
  type SpaceRowView,
} from "@/components/spaces/SpacesRows";
import {
  clearSpacesPaneHover,
  getSpacesPaneHover,
  spacesPaneHoverKey,
} from "@/lib/spaces/spacesPaneHover";
import { useStore } from "@/store";
import { publishConversationMetadata, publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";

afterEach(() => {
  cleanup();
  clearSpacesPaneHover();
  useStore.setState({ focusCtx: null, sessionActivity: {}, sessionTitle: {} });
  providerHistoryMocks.loadRecord.mockReset();
  providerHistoryMocks.loadDetails.mockReset();
  vi.clearAllMocks();
});

/** The row's second line as a person sees it: each run of text with its font,
 * from the nearest element that sets one. */
function infoLineFonts(): [string, "mono" | "ui"][] {
  const lines = document.querySelectorAll('[data-slot="overflow-reveal-text-content"]');
  const line = lines[lines.length - 1];
  const runs: [string, "mono" | "ui"][] = [];
  const walker = document.createTreeWalker(line, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const text = walker.currentNode.textContent ?? "";
    const font = walker.currentNode.parentElement?.closest(".font-mono") ? "mono" : "ui";
    const last = runs[runs.length - 1];
    if (last?.[1] === font) last[0] += text;
    else runs.push([text, font]);
  }
  return runs;
}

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

describe("UnopenedAgentRow", () => {
  const agent: Agent = {
    id: "agent-diff",
    name: "Claude Code",
    provider: "claude",
    projectId: "project-1",
    worktreePath: "/repo/worktree",
    branch: "agent/diff",
    sessionId: "session-1",
    sessionKind: "pty",
  };

  it("leads the info line with when its backend continues the agent", () => {
    const atMs = Date.now() + 60 * 60_000;
    useAgentAttention
      .getState()
      .setRecoveryFacts({
        waits: { [agent.id]: atMs },
        signedOutSwitches: {},
        unknown: {},
      });
    try {
      const { container, rerender } = render(
        <UnopenedAgentRow
          agent={agent}
          displayState="error"
          unread={false}
          projectName="repo"
          detail="agent/diff"
          onOpen={vi.fn()}
          onViewDiff={vi.fn()}
          onFork={vi.fn()}
          onHide={vi.fn()}
          onKill={vi.fn()}
        />,
      );
      const button = () =>
        container.querySelector(`[data-agent-id="${agent.id}"] > button`);
      expect(button()?.textContent).toContain(
        `${agentRecoveryText({ continuesAtMs: atMs })} · agent/diff`,
      );
      expect(
        button()?.querySelector('.agent-status-dot[data-agent-tone="danger"]'),
      ).toBeNull();
      // A person answered before the reset: the agent works again.
      rerender(
        <UnopenedAgentRow
          agent={agent}
          displayState="working"
          unread={false}
          projectName="repo"
          detail="agent/diff"
          onOpen={vi.fn()}
          onViewDiff={vi.fn()}
          onFork={vi.fn()}
          onHide={vi.fn()}
          onKill={vi.fn()}
        />,
      );
      expect(button()?.textContent).not.toContain(
        agentRecoveryText({ continuesAtMs: atMs }),
      );
    } finally {
      useAgentAttention
        .getState()
        .setRecoveryFacts({ waits: {}, signedOutSwitches: {}, unknown: {} });
    }
  });

  it("shows the attention dot for a usage-limit stop and keeps red for real failures (#4724)", () => {
    const { container, rerender } = render(
      <UnopenedAgentRow
        agent={agent}
        displayState="limit"
        unread={false}
        projectName="repo"
        detail="agent/diff"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );
    const dot = () =>
      container.querySelector(
        `[data-agent-id="${agent.id}"] > button .agent-status-dot`,
      );
    expect(dot()?.getAttribute("data-agent-tone")).toBe("attention");
    expect(dot()?.getAttribute("aria-label")).toBe(
      t("agents.status.limitReached"),
    );

    rerender(
      <UnopenedAgentRow
        agent={agent}
        displayState="error"
        unread={false}
        projectName="repo"
        detail="agent/diff"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );
    expect(dot()?.getAttribute("data-agent-tone")).toBe("danger");
    expect(dot()?.getAttribute("aria-label")).toBe(t("agents.status.error"));
  });

  it("uses the shared background-free Pi glyph in unopened rows", () => {
    const piAgent: Agent = {
      ...agent,
      id: "pi-agent",
      name: "pi-99",
      provider: "pi",
      sessionId: "pi-session",
    };
    const { container } = render(
      <UnopenedAgentRow
        agent={piAgent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/pi"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    const row = container.querySelector(`[data-agent-id="${piAgent.id}"]`);
    expect(row?.querySelector("img")).toBeNull();
    expect(row?.querySelector('svg[viewBox="1 1 12 12"]')).toBeTruthy();
  });

  it("uses row click for details and resumes only from the explicit action", async () => {
    const onOpen = vi.fn();
    const recentAgent = {
      ...agent,
      comment: "Older checkpoint summary",
      commentUpdatedAt: Date.now() - 4 * 60_000,
    };
    useStore.setState({
      sessionActivity: {
        [agent.sessionId]: {
          text: "Newest prompt summary with full context",
          at: Date.now() - 3 * 60_000,
        },
      },
    });

    const { container } = render(
      <UnopenedAgentRow
        agent={recentAgent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · Older checkpoint summary"
        onOpen={onOpen}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    const primaryAction = container.querySelector(
      `[data-agent-id="${agent.id}"] > button`,
    );
    expect(primaryAction?.textContent).toContain(
      "Newest prompt summary with full context",
    );
    expect(primaryAction?.classList.contains("cursor-grab!")).toBe(true);
    expect(primaryAction?.classList.contains("active:cursor-grabbing!")).toBe(
      true,
    );
    expect(primaryAction?.textContent).not.toContain(
      "Older checkpoint summary",
    );
    expect(screen.getByText("3분 전")).toBeTruthy();
    // The row button is the one disclosure: no separate arrow button and no
    // leading chevron. The slot stays the provider glyph in every state and
    // the row folds from its own click, the same as the sessions card.
    expect(screen.queryByRole("button", { name: "세부 정보 보기" })).toBeNull();
    expect(primaryAction?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-agent-details]")).toBeNull();
    expect(container.querySelector("[data-unopened-row-chevron]")).toBeNull();

    fireEvent.click(primaryAction as Element);

    expect(primaryAction?.getAttribute("aria-expanded")).toBe("true");

    const details = container.querySelector("[data-agent-details]");
    expect(details?.textContent).toContain(
      "Newest prompt summary with full context",
    );
    expect(details?.textContent).not.toContain("Older checkpoint summary");
    expect(details?.textContent).toContain("응답 대기");
    expect(details?.textContent).toContain("Claude");
    expect(details?.textContent).toContain("repo");
    expect(details?.textContent).toContain("agent/diff");
    expect(details?.textContent).toContain("/repo/worktree");
    expect(details?.className).not.toContain("max-h-");
    const detailsScroll = details?.querySelector(
      "[data-agent-details-scroll]",
    );
    const detailsFooter = details?.querySelector(
      "[data-agent-details-footer]",
    );
    // No nested scroller any more: the card takes its own height and the
    // list scrolls (owner call 2026-09-14).
    expect(detailsScroll?.className).not.toContain("overflow-y-auto");
    expect(detailsScroll?.className).not.toContain("overscroll-contain");
    expect(primaryAction?.getAttribute("aria-expanded")).toBe("true");
    expect(onOpen).not.toHaveBeenCalled();

    const resume = screen.getByRole("button", { name: "재개" });
    expect(resume.getAttribute("data-slot")).toBe("button");
    expect(resume.querySelector("svg")).toBeTruthy();
    expect(detailsScroll?.contains(resume)).toBe(false);
    expect(detailsFooter?.contains(resume)).toBe(true);
    fireEvent.click(resume);
    expect(onOpen).toHaveBeenCalledOnce();
    expect(onOpen).toHaveBeenCalledWith(recentAgent);

    // The same row click closes the details again.
    fireEvent.click(primaryAction as Element);
    expect(container.querySelector("[data-agent-details]")).toBeNull();
    expect(primaryAction?.getAttribute("aria-expanded")).toBe("false");
    expect(onOpen).toHaveBeenCalledOnce();
  });

  it("updates an unopened title from the live session and provider thread", () => {
    const titledAgent: Agent = {
      ...agent,
      id: "agent-live-title",
      name: "agent-live-title",
      sessionId: "session-live-title",
      worktreePath: "/repo/agent-live-title",
      conversationId: "conversation-live-title",
    };
    useStore.setState({
      sessionTitle: {
        [titledAgent.sessionId]: "Terminal session title",
      },
    });
    render(
      <UnopenedAgentRow
        agent={titledAgent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/live-title"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    expect(screen.getByText("Terminal session title")).toBeTruthy();
    act(() => {
      publishConversationTitle(titledAgent.id, "Provider thread title");
    });
    expect(screen.getByText("Provider thread title")).toBeTruthy();
    expect(screen.queryByText("Terminal session title")).toBeNull();
    act(() => {
      publishConversationMetadata(titledAgent.id, titledAgent.conversationId!, {
        title: "Provider thread title", activityAt: null,
        prompt: "Restore my prompt",
      });
    });
    expect(infoLineFonts()).toEqual([["repo · Restore my prompt", "ui"]]);
  });

  it("sets an agent's branch in mono while it has no prompt", () => {
    render(
      <UnopenedAgentRow
        agent={agent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="agent/diff"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );
    expect(infoLineFonts()).toEqual([["agent/diff", "mono"]]);
  });

  it("loads the exact provider history into the scrolling details body", async () => {
    const historyAgent: Agent = {
      ...agent,
      conversationId: "conversation-1",
      runtimeBinding: {
        schemaVersion: 1,
        runtime: "legacy_session_v1",
        source: "local",
        hostId: "local",
        sessionId: agent.sessionId,
      } as unknown as Agent["runtimeBinding"],
    };
    providerHistoryMocks.loadRecord.mockResolvedValue({
      provider: "claude",
      id: "conversation-1",
      cwd: "/repo/worktree",
      title: "Inspect the repository",
      mtime: 100,
      resumeCapability: "exact",
      executionLocation: "local",
      recentTurns: [
        { role: "user", text: "Inspect this repository read-only." },
        { role: "agent", text: "I found one concrete safeguard." },
      ],
      subagentCount: 1,
    });
    providerHistoryMocks.loadDetails.mockResolvedValue({
      subagents: [
        {
          id: "agent-explore",
          title: "Trace session handoff code",
          kind: "Explore",
          status: "completed",
          mtime: 99,
        },
      ],
      totalCount: 1,
    });

    const { container } = render(
      <UnopenedAgentRow
        agent={historyAgent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/diff"
        onOpen={vi.fn()}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    fireEvent.click(
      container.querySelector(
        `[data-agent-id="${agent.id}"] > button`,
      ) as Element,
    );

    expect(
      await screen.findByText("Inspect this repository read-only."),
    ).toBeTruthy();
    expect(screen.getByText("I found one concrete safeguard.")).toBeTruthy();
    expect(await screen.findByText("Trace session handoff code")).toBeTruthy();
    expect(providerHistoryMocks.loadRecord).toHaveBeenCalledWith(
      {
        provider: "claude",
        conversationId: "conversation-1",
        executionLocation: "local",
      },
      [],
    );
    expect(providerHistoryMocks.loadDetails).toHaveBeenCalledWith(
      {
        provider: "claude",
        conversationId: "conversation-1",
        executionLocation: "local",
      },
      [],
    );

    const detailsScroll = container.querySelector(
      "[data-agent-details-scroll]",
    );
    const resume = screen.getByRole("button", { name: "재개" });
    expect(detailsScroll?.contains(resume)).toBe(false);
  });

  it("keeps the row highlighted while its context menu is open and resumes explicitly", async () => {
    const onOpen = vi.fn();
    const { container } = render(
      <UnopenedAgentRow
        agent={agent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/diff"
        onOpen={onOpen}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    const row = container.querySelector<HTMLElement>(
      `[data-agent-id="${agent.id}"]`,
    );
    expect(row).toBeTruthy();
    fireEvent.contextMenu(row as HTMLElement);

    expect(row?.getAttribute("data-state")).toBe("open");
    expect(row?.className).toContain(
      "data-[state=open]:bg-glass-tint-selected",
    );
    const resume = await screen.findByRole("menuitem", {
      name: "재개",
    });
    expect(resume.querySelector("svg")).toBeTruthy();
    fireEvent.click(resume);
    expect(onOpen).toHaveBeenCalledOnce();
    expect(onOpen).toHaveBeenCalledWith(agent);
  });

  it("offers hide-from-list from the context menu without opening the agent", async () => {
    const onOpen = vi.fn();
    const onHide = vi.fn();
    const { container } = render(
      <UnopenedAgentRow
        agent={agent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/diff"
        onOpen={onOpen}
        onViewDiff={vi.fn()}
        onFork={vi.fn()}
        onHide={onHide}
        onKill={vi.fn()}
      />,
    );

    fireEvent.contextMenu(
      container.querySelector(`[data-agent-id="${agent.id}"]`) as Element,
    );
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "목록에서 숨기기" }),
    );
    expect(onHide).toHaveBeenCalledOnce();
    expect(onHide).toHaveBeenCalledWith(agent);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("mutes the agent from its context menu and marks the row as muted", async () => {
    const prevAgents = useStore.getState().agents;
    useStore.setState({ agents: [agent] });
    try {
      const unopened = (current: Agent) => (
        <UnopenedAgentRow
          agent={current}
          displayState="waiting"
          unread={false}
          projectName="repo"
          detail="repo · agent/diff"
          onOpen={vi.fn()}
          onViewDiff={vi.fn()}
          onFork={vi.fn()}
          onHide={vi.fn()}
          onKill={vi.fn()}
        />
      );
      const { container, rerender } = render(unopened(agent));
      expect(screen.queryByRole("img", { name: t("agents.notifications.muted") })).toBeNull();

      fireEvent.contextMenu(
        container.querySelector(`[data-agent-id="${agent.id}"]`) as Element,
      );
      fireEvent.click(
        await screen.findByRole("menuitem", { name: t("agents.notifications.mute") }),
      );
      const muted = useStore.getState().agents[0];
      expect(muted.notificationsMuted).toBe(true);

      rerender(unopened(muted));
      expect(screen.getByRole("img", { name: t("agents.notifications.muted") })).toBeTruthy();
      fireEvent.contextMenu(
        container.querySelector(`[data-agent-id="${agent.id}"]`) as Element,
      );
      fireEvent.click(
        await screen.findByRole("menuitem", { name: t("agents.notifications.unmute") }),
      );
      expect(useStore.getState().agents[0]).toEqual({ ...agent, muteHeld: false });
    } finally {
      useStore.setState({ agents: prevAgents });
    }
  });

  it("opens an unopened agent's diff from its row menu, without opening the agent", async () => {
    const onOpen = vi.fn();
    const onViewDiff = vi.fn();

    const { container } = render(
      <UnopenedAgentRow
        agent={agent}
        displayState="waiting"
        unread={false}
        projectName="repo"
        detail="repo · agent/diff"
        onOpen={onOpen}
        onViewDiff={onViewDiff}
        onFork={vi.fn()}
        onHide={vi.fn()}
        onKill={vi.fn()}
      />,
    );

    fireEvent.contextMenu(container.firstElementChild as Element);
    fireEvent.click(
      await screen.findByRole("menuitem", { name: t("spaces.actions.viewDiff") }),
    );
    expect(onViewDiff).toHaveBeenCalledWith(agent);
    expect(onOpen).not.toHaveBeenCalled();
  });
});
