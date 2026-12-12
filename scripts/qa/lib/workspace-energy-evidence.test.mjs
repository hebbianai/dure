import { describe, expect, test } from "vitest";
import { assertSameEnergyRun, energyEdge, energyPlan, summarizeEnergy } from "./workspace-energy-evidence.mjs";

const plan = { modes: ["none", "read_only", "semantic"], windowMs: 10_000 };
const member = (role, pid, cpuSeconds, wakeups) => ({
  role, pid, label: role, cpuNs: cpuSeconds * 1e9, idleWakeups: wakeups / 10,
  interruptWakeups: wakeups, startedAt: pid * 1000,
});
const point = (ordinal, mode, edge, atMs, appCpu, webCpu, wakeups) => ({
  ordinal, mode, edge, atMs,
  members: [member("app", 1, appCpu, wakeups), member("webcontent", 2, webCpu, wakeups * 2)],
});

const evidence = { phase: "observers", sessions: 20, windows: [{ ordinal: 1, mode: "read_only", facts: { recordsPerSecond: 8 } }] };

describe("workspace energy evidence", () => {
  test("has a plan for each energy phase only", () => {
    expect(energyPlan("hidden_spaces").modes).toContain("held");
    expect(energyPlan("observers").modes).toContain("semantic");
    expect(energyPlan("background_panes").modes).toContain("paced");
    expect(() => energyPlan("retention")).toThrow("no energy plan for phase retention");
  });

  test("parses only the bracketing QA phases", () => {
    expect(energyEdge("energy:3:semantic:end")).toEqual({ ordinal: 3, mode: "semantic", edge: "end" });
    expect(energyEdge("energy_enter:3:semantic")).toBeUndefined();
    expect(energyEdge("energy:1:held:middle")).toBeUndefined();
    expect(energyEdge(undefined)).toBeUndefined();
  });

  test("tells a reloaded page from one that moved on", () => {
    const captured = [{ ordinal: 0, mode: "none", edge: "start" }, { ordinal: 0, mode: "none", edge: "end" }];
    for (const phase of ["energy:0:none:end", "energy_enter:1:read_only", "energy:1:read_only:start", "cleanup", "complete"]) {
      expect(() => assertSameEnergyRun(phase, captured)).not.toThrow();
    }
    for (const phase of ["setup", "initial", "energy_enter:0:none", "energy:0:none:start"]) {
      expect(() => assertSameEnergyRun(phase, captured)).toThrow("the QA page restarted during the measurement");
    }
    expect(() => assertSameEnergyRun("setup", [])).not.toThrow();
  });

  test("turns cumulative counters into per-window rates and per-mode means", () => {
    const points = [
      point(0, "none", "start", 0, 10, 20, 100), point(0, "none", "end", 10_000, 11, 21, 200),
      point(1, "read_only", "start", 20_000, 20, 30, 300), point(1, "read_only", "end", 30_000, 25, 36, 1300),
      point(2, "semantic", "start", 40_000, 30, 40, 1400), point(2, "semantic", "end", 50_000, 31.5, 41, 1600),
    ];
    const summary = summarizeEnergy({ points, evidence, plan });

    expect(summary.windows.map(({ mode, seconds }) => [mode, seconds])).toEqual([
      ["none", 10], ["read_only", 10], ["semantic", 10]]);
    expect(summary.sessions).toBe(20);
    expect(summary.windows.map(({ facts }) => facts)).toEqual([{}, { recordsPerSecond: 8 }, {}]);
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
    expect(() => summarizeEnergy({ points: [start], evidence, plan: { modes: ["none"], windowMs: 1000 } }))
      .toThrow("window 0 (none) was not bracketed");
    expect(() => summarizeEnergy({ points: [start, end], evidence, plan: { modes: ["none", "semantic"], windowMs: 1000 } }))
      .toThrow("window 1 (semantic) was not bracketed");
    expect(() => summarizeEnergy({ points: [start, end], evidence, plan: { modes: ["semantic"], windowMs: 1000 } }))
      .toThrow("ran the wrong mode");
    const recycled = { ...end, members: end.members.map((entry) => ({ ...entry, startedAt: entry.startedAt + 1 })) };
    expect(() => summarizeEnergy({ points: [start, recycled], evidence, plan: { modes: ["none"], windowMs: 1000 } }))
      .toThrow("QA process changed during the window: app");
    expect(() => summarizeEnergy({ points: [start, end], evidence, plan: { modes: ["none"], windowMs: 3000 } }))
      .toThrow("window 0 (none) was captured too late");
    const swapped = { ...end, mode: "semantic" };
    expect(() => summarizeEnergy({ points: [start, swapped], evidence, plan: { modes: ["none"], windowMs: 1000 } }))
      .toThrow("ran the wrong mode");
  });
});
