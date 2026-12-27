import { describe, expect, it, vi } from "vitest";
import {
  neighborDesktopIds,
  DesktopMountRequests,
  onDesktopPrewarmRequest,
  requestDesktopPrewarm,
} from "@/lib/workspace/desktop/desktopPrewarm";

describe("desktopPrewarm channel", () => {
  it("delivers requests to subscribers until they unsubscribe", () => {
    const seen: string[] = [];
    const stop = onDesktopPrewarmRequest((id) => seen.push(id));
    requestDesktopPrewarm("d1");
    requestDesktopPrewarm("d2");
    stop();
    requestDesktopPrewarm("d3");
    expect(seen).toEqual(["d1", "d2"]);
  });
});

describe("neighborDesktopIds", () => {
  const spaces = [
    { id: "a" },
    { id: "b" },
    { id: "moved", kind: "popout" },
    { id: "c" },
  ];

  it("names the Spaces on both sides of the active one, the next one first", () => {
    expect(
      neighborDesktopIds([{ id: "a" }, { id: "b" }, { id: "c" }], "b"),
    ).toEqual(["c", "a"]);
    expect(neighborDesktopIds(spaces, "a")).toEqual(["b"]);
  });

  it("passes over a popout Space, which lives in its own window", () => {
    expect(neighborDesktopIds(spaces, "b")).toEqual(["c", "a"]);
    expect(neighborDesktopIds(spaces, "c")).toEqual(["b"]);
  });

  it("names none for a popout Space, a lone Space or an unknown one", () => {
    expect(neighborDesktopIds(spaces, "moved")).toEqual([]);
    expect(neighborDesktopIds([{ id: "a" }], "a")).toEqual([]);
    expect(neighborDesktopIds(spaces, "gone")).toEqual([]);
    expect(neighborDesktopIds(spaces, undefined)).toEqual([]);
  });
});

describe("DesktopMountRequests", () => {
  it("keeps each Space for a minute after it was last asked for", () => {
    vi.useFakeTimers();
    const requests = new DesktopMountRequests();
    requests.add("a");
    vi.advanceTimersByTime(30_000);
    requests.add("b");
    expect(requests.ids()).toEqual(["a", "b"]);
    requests.add("a");
    expect(requests.ids()).toEqual(["b", "a"]);
    vi.advanceTimersByTime(45_000);
    requests.add("c");
    expect(requests.ids()).toEqual(["b", "a", "c"]);
    vi.advanceTimersByTime(30_000);
    expect(requests.ids()).toEqual(["c"]);
    vi.useRealTimers();
  });
});
