import { describe, expect, it } from "vitest";
import {
  deckSpaces,
  visibleActiveDesktopId,
} from "@/lib/workspace/desktop/activeDesktop";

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

describe("deckSpaces", () => {
  const spaces = [
    { id: "a" },
    { id: "moved", kind: "popout" },
    { id: "b" },
  ];

  it("leaves out a popout Space, which lives in its own window", () => {
    expect(deckSpaces(spaces, "a").map((space) => space.id)).toEqual(["a", "b"]);
    expect(deckSpaces(spaces, undefined).map((space) => space.id)).toEqual([
      "a",
      "b",
    ]);
  });

  it("keeps the popout Space the window shows", () => {
    expect(deckSpaces(spaces, "moved").map((space) => space.id)).toEqual([
      "a",
      "moved",
      "b",
    ]);
  });
});
