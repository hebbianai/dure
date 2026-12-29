import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createAgentLoadRow } from "./agentLoadRow";
import type { HubProbeSession } from "./ipc";

describe("looking for the handover session", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  function terminal() {
    const session = { session_id: "old", terminal_epoch: "epoch" };
    const fresh = vi.fn<() => Promise<HubProbeSession[] | undefined>>(async () => []);
    const changed = vi.fn();
    const move = vi.fn(async (_next: HubProbeSession) => false);
    const row = createAgentLoadRow({ load: {
      hubId: "hub", target: { agentId: "a", boxId: "box" }, fresh,
      terminal: { session, move },
    } }, true, changed);
    const read = (state: "waiting" | "writing" | "starting") => row.read({
      agent_load_v1: true,
      agent_load: { can_handover: false, can_compact: false, handover: { episode: "h", state } },
    });
    return { row, fresh, read, changed, move };
  }

  it.each(["waiting", "writing"] as const)("stops looking when the watch returns still %s", async (phase) => {
    const { row, fresh, read } = terminal();
    read(phase);
    row.ended();
    await vi.advanceTimersByTimeAsync(0);
    expect(fresh).toHaveBeenCalledTimes(1);
    read(phase);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(fresh).toHaveBeenCalledTimes(1);
    expect(row.following()).toBeUndefined();
    row.ended();
    expect(fresh).toHaveBeenCalledTimes(2);
    read(phase);
    read("starting");
    expect(fresh).toHaveBeenCalledTimes(3);
    row.hide();
  });

  it("counts refused attachments toward the same two minutes as empty listings", async () => {
    const { row, fresh, read, move } = terminal();
    read("starting");
    await vi.advanceTimersByTimeAsync(60_000);
    fresh.mockResolvedValue([{
      ready: true, conversation: true, session_id: "next", box_id: "box", presentation: { agentId: "a" },
    } as HubProbeSession]);
    await vi.advanceTimersByTimeAsync(59_999);
    expect(move).toHaveBeenCalled();
    expect(row.following()).toBe("h");
    await vi.advanceTimersByTimeAsync(1);
    expect(row.following()).toBeUndefined();
    expect(row.moving()).toBe(false);
    const attempts = move.mock.calls.length;
    await vi.advanceTimersByTimeAsync(30_000);
    expect(move).toHaveBeenCalledTimes(attempts);
    row.hide();
  });

  it("backs off from one to five seconds between fresh listings", async () => {
    const { row, fresh, read } = terminal();
    read("starting");
    for (const [index, delay] of [1000, 2000, 4000, 5000, 5000].entries()) {
      await vi.advanceTimersByTimeAsync(delay - 1);
      expect(fresh).toHaveBeenCalledTimes(index + 1);
      await vi.advanceTimersByTimeAsync(1);
      expect(fresh).toHaveBeenCalledTimes(index + 2);
    }
    row.hide();
  });

  it.each(["offline", "error"])("requires two consecutive minutes of reachable misses after %s", async (failure) => {
    const { row, fresh, read, changed } = terminal();
    read("starting");
    await vi.advanceTimersByTimeAsync(90_000);
    fresh.mockImplementation(async () => {
      if (failure === "error") throw new Error("Listing failed");
      return undefined;
    });
    await vi.advanceTimersByTimeAsync(150_000);
    expect(row.following()).toBe("h");
    fresh.mockResolvedValue([]);
    await vi.advanceTimersByTimeAsync(119_999);
    expect(row.following()).toBe("h");
    changed.mockClear();
    await vi.advanceTimersByTimeAsync(6_000);
    expect(row.moving()).toBe(false);
    expect(changed).toHaveBeenCalled();
    const attempts = fresh.mock.calls.length;
    row.ended();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(fresh).toHaveBeenCalledTimes(attempts);
    read("starting");
    expect(fresh).toHaveBeenCalledTimes(attempts + 1);
    row.hide();
  });
});
