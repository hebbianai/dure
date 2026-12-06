import { describe, expect, test } from "vitest";
import { observerEnergyEdge, summarizeObserverEnergy } from "./workspace-observer-energy-evidence.mjs";

const plan = { modes: ["none", "read_only", "semantic"] };
const member = (role, pid, cpuSeconds, wakeups) => ({
  role, pid, label: role, cpuNs: cpuSeconds * 1e9, idleWakeups: wakeups / 10,
  interruptWakeups: wakeups, startedAt: pid * 1000,
});
const point = (ordinal, mode, edge, atMs, appCpu, webCpu, wakeups) => ({
  ordinal, mode, edge, atMs,
  members: [member("app", 1, appCpu, wakeups), member("webcontent", 2, webCpu, wakeups * 2)],
});

describe("observer energy evidence", () => {
  test("parses only the bracketing QA phases", () => {
    expect(observerEnergyEdge("observer_energy:3:semantic:end")).toEqual({ ordinal: 3, mode: "semantic", edge: "end" });
    expect(observerEnergyEdge("observer_energy_attach:3:semantic")).toBeUndefined();
    expect(observerEnergyEdge("observer_energy:1:viewer:start")).toBeUndefined();
    expect(observerEnergyEdge(undefined)).toBeUndefined();
  });

  test("turns cumulative counters into per-window rates and per-mode means", () => {
    const points = [
      point(0, "none", "start", 0, 10, 20, 100), point(0, "none", "end", 10_000, 11, 21, 200),
      point(1, "read_only", "start", 20_000, 20, 30, 300), point(1, "read_only", "end", 30_000, 25, 36, 1300),
      point(2, "semantic", "start", 40_000, 30, 40, 1400), point(2, "semantic", "end", 50_000, 31.5, 41, 1600),
    ];
    const summary = summarizeObserverEnergy({ points, observers: 20, plan });

    expect(summary.windows.map(({ mode, seconds }) => [mode, seconds])).toEqual([
      ["none", 10], ["read_only", 10], ["semantic", 10]]);
    expect(summary.byMode.none.app).toEqual({
      cpuPercent: 10, interruptWakeupsPerSecond: 10, idleWakeupsPerSecond: 1 });
    expect(summary.byMode.read_only.app.cpuPercent).toBe(50);
    expect(summary.byMode.read_only.webcontent.cpuPercent).toBe(60);
    expect(summary.byMode.semantic.app.cpuPercent).toBe(15);
    expect(summary.byMode.semantic.webcontent.interruptWakeupsPerSecond).toBe(40);
  });

  test("fails unless every planned window was bracketed in its mode", () => {
    const start = point(0, "none", "start", 0, 1, 1, 1);
    const end = point(0, "none", "end", 1000, 2, 2, 2);
    expect(() => summarizeObserverEnergy({ points: [start], observers: 1, plan: { modes: ["none"] } }))
      .toThrow("window 0 (none) was not bracketed");
    expect(() => summarizeObserverEnergy({ points: [start, end], observers: 1, plan: { modes: ["none", "semantic"] } }))
      .toThrow("window 1 (semantic) was not bracketed");
    expect(() => summarizeObserverEnergy({ points: [start, end], observers: 1, plan: { modes: ["semantic"] } }))
      .toThrow("ran the wrong mode");
    const recycled = { ...end, members: end.members.map((entry) => ({ ...entry, startedAt: entry.startedAt + 1 })) };
    expect(() => summarizeObserverEnergy({ points: [start, recycled], observers: 1, plan: { modes: ["none"] } }))
      .toThrow("QA process changed during the window: app");
    const swapped = { ...end, mode: "semantic" };
    expect(() => summarizeObserverEnergy({ points: [start, swapped], observers: 1, plan: { modes: ["none"] } }))
      .toThrow("ran the wrong mode");
  });
});
