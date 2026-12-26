import type { DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { withDesktopDockview } from "@/lib/workspace/dock";
import { registerDockview, unregisterDockview } from "@/lib/workspace/dock/dockRegistry";
import { onSpaceWindowRequest } from "@/lib/workspace/window/spaceWindow";
import { useStore } from "@/store";

const thisWindow = vi.hoisted(() => ({ label: "main" as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
  currentWindowLabel: () => thisWindow.label,
}));

const spacesAtStart = useStore.getState().spaces;
const activeAtStart = useStore.getState().activeSpaceId;
const mounted = {} as DockviewApi;
const asked: string[] = [];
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
  stopListening = onSpaceWindowRequest((spaceId) => asked.push(spaceId));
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
    expect(asked).toEqual(["held"]);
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
