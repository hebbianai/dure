import type { DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { restoreHiddenFilePaneOnDesktop } from "@/lib/files/fileViewerPane";
import { openAgentPanelOnDesktop, withDesktopDockview } from "@/lib/workspace/dock";
import { registerDockview, unregisterDockview } from "@/lib/workspace/dock/dockRegistry";
import { openBrowserPanelOnDesktop } from "@/lib/workspace/dock/openBrowserPanel";
import { openMobileSimulatorPanelOnDesktop } from "@/lib/workspace/dock/openMobileSimulatorPanel";
import { openTerminalOnDesktop } from "@/lib/workspace/dock/terminalOpen";
import type { HiddenFilePaneRecord } from "@/lib/workspace/pane/hiddenFilePanesStore";
import {
  onSpaceWindowRequest,
  type SpaceWindowAction,
  type SpaceWindowRequest,
} from "@/lib/workspace/window/spaceWindow";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const thisWindow = vi.hoisted(() => ({ label: "main" as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
  currentWindowLabel: () => thisWindow.label,
}));

const spacesAtStart = useStore.getState().spaces;
const activeAtStart = useStore.getState().activeSpaceId;
const mounted = {} as DockviewApi;
const asked: SpaceWindowRequest[] = [];
let stopListening = () => {};

beforeEach(() => {
  thisWindow.label = "main";
  useStore.setState({
    spaces: [
      { id: "one", name: "One" },
      { id: "two", name: "Two" },
      { id: "held", name: "Held", kind: "popout", originSpaceId: "one" },
    ],
    activeSpaceId: "one",
  });
  stopListening = onSpaceWindowRequest((request) => asked.push(request));
});

afterEach(() => {
  stopListening();
  asked.length = 0;
  unregisterDockview("two", mounted);
  unregisterDockview("held", mounted);
  vi.useRealTimers();
  useStore.setState({ spaces: spacesAtStart, activeSpaceId: activeAtStart });
});

describe("an action on a Space", () => {
  it("runs once the Space this window goes to is mounted", () => {
    vi.useFakeTimers();
    const action = vi.fn();

    withDesktopDockview("two", action);
    expect(useStore.getState().activeSpaceId).toBe("two");
    expect(action).not.toHaveBeenCalled();

    registerDockview("two", mounted);
    vi.advanceTimersByTime(200);
    expect(action.mock.calls).toEqual([[mounted]]);
    expect(asked).toEqual([]);
  });

  it("does not run in another window for a popout Space, whose window is asked for", () => {
    // A pane lookup can leave this window a copy of the Space that it never shows.
    registerDockview("held", mounted);
    const action = vi.fn();

    withDesktopDockview("held", action);

    expect(action).not.toHaveBeenCalled();
    expect(useStore.getState().activeSpaceId).toBe("one");
    expect(asked).toEqual([{ spaceId: "held" }]);
  });

  it("asks the window of a popout Space to do it, as the caller describes it", () => {
    registerDockview("held", mounted);
    const action = vi.fn();
    const described: SpaceWindowAction = { kind: "open-browser", url: "" };

    withDesktopDockview("held", action, described);

    expect(action).not.toHaveBeenCalled();
    expect(useStore.getState().activeSpaceId).toBe("one");
    expect(asked).toEqual([{ spaceId: "held", action: described }]);
  });

  it("does it here, and asks no window, where this window shows the Space", () => {
    registerDockview("two", mounted);
    const action = vi.fn();

    withDesktopDockview("two", action, { kind: "open-mobile-simulator" });

    expect(action.mock.calls).toEqual([[mounted]]);
    expect(asked).toEqual([]);
  });

  it("does not wait in another window for a popout Space to be mounted", () => {
    vi.useFakeTimers();
    const action = vi.fn();

    withDesktopDockview("held", action);
    expect(vi.getTimerCount()).toBe(0);

    registerDockview("held", mounted);
    vi.advanceTimersByTime(6_000);
    expect(action).not.toHaveBeenCalled();
  });

  it("runs in a popout Space's own window", () => {
    thisWindow.label = "win-popout-held";
    registerDockview("held", mounted);
    const action = vi.fn();

    withDesktopDockview("held", action);

    expect(action.mock.calls).toEqual([[mounted]]);
    expect(asked).toEqual([]);
  });
});

describe("what opens on a Space that is in its own window", () => {
  const agent = { id: "agent-1" } as Agent;
  const record = { desktopId: "held" } as HiddenFilePaneRecord;
  const opened: ReadonlyArray<readonly [string, () => void, SpaceWindowAction]> = [
    [
      "an agent's pane",
      () => openAgentPanelOnDesktop("held", agent),
      { kind: "open-agent", agentId: "agent-1" },
    ],
    [
      "a terminal where the person last was",
      () => openTerminalOnDesktop("held", { kind: "inherited" }),
      { kind: "open-terminal", terminal: { kind: "inherited" } },
    ],
    [
      "a terminal in a folder on a host",
      () => openTerminalOnDesktop("held", { kind: "ssh", hostId: "host-1", cwd: "/srv" }),
      { kind: "open-terminal", terminal: { kind: "ssh", hostId: "host-1", cwd: "/srv" } },
    ],
    [
      "the browser",
      () => openBrowserPanelOnDesktop("held"),
      { kind: "open-browser", url: "" },
    ],
    [
      "the browser at an address",
      () => openBrowserPanelOnDesktop("held", "https://example.com/"),
      { kind: "open-browser", url: "https://example.com/" },
    ],
    [
      "the mobile simulator",
      () => openMobileSimulatorPanelOnDesktop("held"),
      { kind: "open-mobile-simulator" },
    ],
    [
      "a hidden file pane",
      () => restoreHiddenFilePaneOnDesktop("held", "file-1", record),
      { kind: "restore-file-pane", panelId: "file-1" },
    ],
  ];

  it.each(opened)("asks that window for %s", (_, open, action) => {
    // A pane lookup can leave this window a copy of the Space that it never shows.
    const panels = vi.fn(() => []);
    const copy = {
      get panels() {
        return panels();
      },
    } as unknown as DockviewApi;
    registerDockview("held", copy);
    try {
      open();
      expect(asked).toEqual([{ spaceId: "held", action }]);
      expect(panels).not.toHaveBeenCalled();
      expect(useStore.getState().activeSpaceId).toBe("one");
    } finally {
      unregisterDockview("held", copy);
    }
  });
});
