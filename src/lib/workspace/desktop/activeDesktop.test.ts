import { afterEach, describe, expect, it, vi } from "vitest";
import { visibleActiveDesktopId } from "@/lib/workspace/desktop/activeDesktop";

const thisWindow = vi.hoisted(() => ({ label: undefined as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", () => ({
  currentWindowLabel: () => thisWindow.label,
}));

afterEach(() => {
  thisWindow.label = undefined;
});

describe("visibleActiveDesktopId", () => {
  const spaces = [{ id: "a" }, { id: "b" }];

  it("returns the stored active desktop when it exists", () => {
    expect(visibleActiveDesktopId(spaces, "b")).toBe("b");
  });

  it("falls back to the first desktop when the stored id is stale", () => {
    expect(visibleActiveDesktopId(spaces, "removed")).toBe("a");
    expect(visibleActiveDesktopId(spaces, undefined)).toBe("a");
  });

  it("returns undefined with no spaces", () => {
    expect(visibleActiveDesktopId([], "a")).toBeUndefined();
  });
});

describe("the Space a window displays while a pane is in its own window", () => {
  const spaces = [{ id: "held", kind: "popout" as const }, { id: "a" }, { id: "b" }];

  it("is the first Space the window can show when the active one is gone", () => {
    thisWindow.label = "main";
    expect(visibleActiveDesktopId(spaces, "removed")).toBe("a");
    expect(visibleActiveDesktopId(spaces, undefined)).toBe("a");
  });

  it("is never a popout Space in another window, even as the active one", () => {
    thisWindow.label = "main";
    expect(visibleActiveDesktopId(spaces, "held")).toBe("a");
    thisWindow.label = "win-1766700000000-1";
    expect(visibleActiveDesktopId(spaces, "held")).toBe("a");
  });

  it("is the popout Space in its own window", () => {
    thisWindow.label = "win-popout-held";
    expect(visibleActiveDesktopId(spaces, "held")).toBe("held");
  });

  it("is nothing where only a popout Space of another window is listed", () => {
    thisWindow.label = "main";
    expect(visibleActiveDesktopId([spaces[0]], "held")).toBeUndefined();
  });
});
