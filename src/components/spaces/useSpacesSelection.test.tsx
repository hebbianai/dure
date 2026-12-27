// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { MouseEvent } from "react";
import { useSpacesSelection } from "@/components/spaces/useSpacesSelection";
import type { SpaceRow } from "@/components/spaces/useSpaces";
import { showErrorToast } from "@/lib/toast";
import { standaloneDiffKey } from "@/lib/scm/review/diffReviewCapability";
import { openSessionDiffPanel } from "@/lib/workspace/dock/openScmPanel";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => {
  const agent = { id: "agent-1" } as Agent;
  const state = {
    addSpace: vi.fn(),
    agents: [agent],
    uiPrefs: undefined as { confirmClosePinnedTab: boolean } | undefined,
  };
  return {
    agent,
    state,
    confirmDialog: vi.fn(),
    closeSpacePanes: vi.fn(),
    movePanelsToDesktop: vi.fn(),
  };
});

vi.mock("@/store", () => {
  const useStore = Object.assign(
    (selector: (state: typeof mocks.state) => unknown) => selector(mocks.state),
    { getState: () => mocks.state },
  );
  return { useStore };
});

vi.mock("@tauri-apps/plugin-dialog", () => ({
  ask: vi.fn(),
  confirm: mocks.confirmDialog,
  message: vi.fn(),
}));

vi.mock("@/lib/workspace/dock/openScmPanel", () => ({
  openSessionDiffPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/dock", () => ({
  movePanelsToDesktop: mocks.movePanelsToDesktop,
  openAgentPanel: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({ showErrorToast: vi.fn() }));
vi.mock("@/lib/spaces/closeSpacePanes", () => ({closeSpacePanes: mocks.closeSpacePanes}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/dock/panelFocusHandoff")>()),
  navigateToPanel: vi.fn(),
}));

describe("useSpacesSelection agent removal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.confirmDialog.mockReset();
    mocks.closeSpacePanes.mockReset();
    mocks.state.agents = [mocks.agent];
    mocks.state.uiPrefs = undefined;
  });


  it("confirms the exact selection and never sends a registered agent to removal", async () => {
    const spaces = [
      { key: "one", panelId: "slot", desktopId: "d1", kind: "agent", agentId: "agent-1" },
      { key: "two", panelId: "slot", desktopId: "d2", kind: "term", localShellRuntime: "hmux_standalone_v1" as const },
    ] as unknown as SpaceRow[];
    const { result } = renderHook(() => useSpacesSelection({
      spaces, selectionOrder: ["one", "two"], diffCapabilities: new Map(), probeDiffCapability: vi.fn(),
    }));
    const click = { metaKey: true, preventDefault: vi.fn() } as unknown as MouseEvent;
    mocks.closeSpacePanes.mockResolvedValue({ failed: [] });
    await act(async () => { result.current.menuHandlers.onClose("one"); });
    expect(result.current.closeConfirm).toBeNull();
    expect(mocks.closeSpacePanes).toHaveBeenCalledExactlyOnceWith([expect.objectContaining({ agentId: "agent-1" })]);
    mocks.closeSpacePanes.mockClear();
    act(() => result.current.menuHandlers.onClose("two"));
    expect(result.current.closeConfirm?.question).toContain("되돌릴 수 없");
    expect(result.current.closeConfirm?.question).not.toContain("에이전트");
    act(() => result.current.cancelCloseConfirm());
    expect(mocks.closeSpacePanes).not.toHaveBeenCalled();
    act(() => {
      result.current.onSpaceClick(click, "one", "d1");
      result.current.onSpaceClick(click, "two", "d2");
    });
    act(() => result.current.menuHandlers.onClose("one"));
    expect(result.current.closeConfirm?.question).toContain("pane 2개");
    expect(result.current.closeConfirm?.confirmLabel).toBe("pane 2개 닫기");
    expect(result.current.closeConfirm?.question).toContain("터미널 1개");
    expect(result.current.closeConfirm?.question).toContain("프로그램이 멈춥니다");
    expect(result.current.closeConfirm?.question).toContain("에이전트는 계속 실행");
    act(() => result.current.clearSelection());
    mocks.closeSpacePanes.mockResolvedValue({ failed: [] });
    await act(() => result.current.confirmClose());
    expect(mocks.closeSpacePanes).toHaveBeenCalledWith([
      expect.objectContaining({ panelId: "slot", desktopId: "d1", agentId: "agent-1" }),
      expect.objectContaining({ panelId: "slot", desktopId: "d2", localShellRuntime: "hmux_standalone_v1" as const }),
    ]);
  });

  it("asks before it closes a pinned agent's pane, unless the person turned that off", async () => {
    const spaces = [
      { key: "one", panelId: "slot", desktopId: "d1", kind: "agent", agentId: "agent-1", pinned: true },
    ] as unknown as SpaceRow[];
    const { result } = renderHook(() => useSpacesSelection({
      spaces, selectionOrder: ["one"], diffCapabilities: new Map(), probeDiffCapability: vi.fn(),
    }));
    mocks.closeSpacePanes.mockResolvedValue({ failed: [] });
    act(() => result.current.menuHandlers.onClose("one"));
    expect(result.current.closeConfirm?.question).toContain("에이전트는 계속 실행");
    expect(mocks.closeSpacePanes).not.toHaveBeenCalled();
    act(() => result.current.cancelCloseConfirm());
    mocks.state.uiPrefs = { confirmClosePinnedTab: false };
    await act(async () => { result.current.menuHandlers.onClose("one"); });
    expect(mocks.closeSpacePanes).toHaveBeenCalledOnce();
  });

  it("never sends a terminal that could not be ended to its X", async () => {
    const spaces = [
      { key: "one", panelId: "one", desktopId: "d1", kind: "term", localShellRuntime: "hmux_standalone_v1" as const },
    ] as unknown as SpaceRow[];
    const { result } = renderHook(() => useSpacesSelection({
      spaces, selectionOrder: ["one"], diffCapabilities: new Map(), probeDiffCapability: vi.fn(),
    }));
    mocks.closeSpacePanes.mockImplementation(async (items) => ({ failed: items }));
    act(() => result.current.menuHandlers.onClose("one"));
    await act(() => result.current.confirmClose());
    expect(showErrorToast).toHaveBeenCalledExactlyOnceWith("터미널을 종료하지 못했습니다. 아직 열려 있습니다.");
    mocks.closeSpacePanes.mockImplementation(async (items) => ({
      failed: [...items, { panelId: "file", desktopId: "d1", kind: "editor" }],
    }));
    act(() => result.current.menuHandlers.onClose("one"));
    await act(() => result.current.confirmClose());
    expect(showErrorToast).toHaveBeenLastCalledWith(
      "터미널을 종료하지 못했습니다. 아직 열려 있습니다. pane 1개를 닫지 못했습니다. 각 pane의 X로 닫을 수 있습니다.",
    );
  });

  it("moves the whole selection to a specific desktop, skipping rows already there", async () => {
    const first = {
      key: "term:1",
      desktopId: "desktop-1",
      sessionId: "session-1",
      kind: "term",
      managedPromotion: "hidden",
    } as SpaceRow;
    const second = {
      key: "term:2",
      desktopId: "desktop-2",
      sessionId: "session-2",
      kind: "term",
      managedPromotion: "hidden",
    } as SpaceRow;
    const hook = renderHook(() =>
      useSpacesSelection({
        spaces: [first, second],
        selectionOrder: [first, second].map((row) => row.key),
        diffCapabilities: new Map(),
        probeDiffCapability: vi.fn(),
      }),
    );
    const metaClick = { metaKey: true, preventDefault: () => {} } as MouseEvent;
    act(() => {
      hook.result.current.onSpaceClick(metaClick, first.key, "desktop-1");
    });
    act(() => {
      hook.result.current.onSpaceClick(metaClick, second.key, "desktop-2");
    });

    await act(async () => {
      await hook.result.current.menuHandlers.onMoveToDesktop(
        first.key,
        "desktop-2",
      );
    });

    // 드래그 드롭과 같은 의미 — 대상에 이미 있는 행은 이동 목록에서 빠진다.
    expect(mocks.movePanelsToDesktop).toHaveBeenCalledOnce();
    expect(mocks.movePanelsToDesktop).toHaveBeenCalledWith(
      [{ panelId: first.key, fromDesktopId: "desktop-1" }],
      "desktop-2",
    );
    expect(hook.result.current.selected.size).toBe(0);

    mocks.movePanelsToDesktop.mockClear();
    await act(async () => {
      await hook.result.current.menuHandlers.onMoveToDesktop(
        second.key,
        "desktop-2",
      );
    });
    // 전부 이미 대상에 있으면 이동 자체가 없다.
    expect(mocks.movePanelsToDesktop).not.toHaveBeenCalled();
  });
});

describe("useSpacesSelection picking", () => {
  const order = ["a", "b", "c", "d", "e"];
  const click = (modifiers: Partial<MouseEvent> = {}) =>
    ({
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      preventDefault: vi.fn(),
      ...modifiers,
    }) as unknown as MouseEvent;

  it("keeps every pick when clicks land before a render", () => {
    const hook = renderHook(() =>
      useSpacesSelection({
        spaces: [],
        selectionOrder: order,
        diffCapabilities: new Map(),
        probeDiffCapability: vi.fn(),
      }),
    );
    act(() => {
      const { onSpaceClick } = hook.result.current;
      onSpaceClick(click(), "a", "desktop-1");
      onSpaceClick(click({ shiftKey: true }), "c", "desktop-1");
      onSpaceClick(click({ metaKey: true }), "e", "desktop-1");
    });
    expect([...hook.result.current.selected].sort()).toEqual([
      "a",
      "b",
      "c",
      "e",
    ]);
  });
});

describe("useSpacesSelection standalone Diff", () => {
  const remote = {
    key: "pane-remote-shell",
    desktopId: "desktop-1",
    sessionId: "session-remote",
    kind: "term",
    cwd: "/srv/work/src",
    hostId: "host-a",
    title: "Shell",
    managedPromotion: "hidden",
  } as SpaceRow;

  beforeEach(() => vi.clearAllMocks());

  function selection(
    diffCapabilities: Parameters<typeof useSpacesSelection>[0]["diffCapabilities"],
    probeDiffCapability = vi.fn(),
  ) {
    return renderHook(() =>
      useSpacesSelection({
        spaces: [remote],
        selectionOrder: [remote.key],
        diffCapabilities,
        probeDiffCapability,
      }),
    );
  }

  it("asks the terminal's Host about its folder when its menu opens", () => {
    const probe = vi.fn();
    const hook = selection(new Map(), probe);

    act(() => hook.result.current.onContextMenuOpenChange(remote.key, true));

    expect(probe).toHaveBeenCalledExactlyOnceWith({
      cwd: "/srv/work/src",
      hostId: "host-a",
    });
  });

  it("opens the review on the terminal's Host once its folder can be read there", () => {
    const hook = selection(
      new Map([
        [
          standaloneDiffKey({ cwd: "/srv/work/src", hostId: "host-a" }),
          { status: "available", worktreePath: "/srv/work" },
        ],
      ]),
    );

    hook.result.current.menuHandlers.onViewDiff(remote.key);

    expect(openSessionDiffPanel).toHaveBeenCalledExactlyOnceWith(
      "desktop-1",
      "session-remote",
      { cwd: "/srv/work/src", hostId: "host-a" },
      "Shell",
    );
  });

  it("does not open a remote review on a local answer for the same path", () => {
    const hook = selection(
      new Map([
        [
          standaloneDiffKey({ cwd: "/srv/work/src" }),
          { status: "available", worktreePath: "/srv/work" },
        ],
      ]),
    );

    hook.result.current.menuHandlers.onViewDiff(remote.key);

    expect(openSessionDiffPanel).not.toHaveBeenCalled();
  });
});
