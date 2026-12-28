import { describe, expect, it } from "vitest";
import {
  isScanning,
  isUsageScope,
  providerSummaryCounts,
  providersInScope,
  scanningProviders,
  toggleScanning,
  usageLogProviders,
} from "@/lib/usage/usageScope";

describe("scanningProviders", () => {
  it("treats an absent preference as everything on", () => {
    // 기본값을 꺼짐으로 두면 기존 사용자의 화면이 갑자기 비어버린다.
    expect(scanningProviders(undefined)).toEqual(["claude", "codex"]);
  });

  it("uses only saved choices while detection is pending or failed", () => {
    const unknown = { installedAgentsDetected: false, installedAgents: [] };
    expect(usageLogProviders({ ...unknown, uiPrefs: {} })).toEqual(["claude", "codex"]);
    expect(usageLogProviders({ ...unknown, uiPrefs: { usageScanProviders: ["claude"] } })).toEqual(["claude"]);
    expect(usageLogProviders({ ...unknown, uiPrefs: { usageScanProviders: [] } })).toEqual([]);
    expect(usageLogProviders({ ...unknown, installedAgentsDetected: true, uiPrefs: {} })).toEqual([]);
  });

  it("intersects saved choices with a successful probe, including no installations", () => {
    expect(scanningProviders(undefined, ["codex", "gemini"])).toEqual(["codex"]);
    expect(scanningProviders(["claude"], [])).toEqual([]);
    expect(scanningProviders(["claude"], ["codex", "claude"])).toEqual(["claude"]);
    expect(scanningProviders([], ["claude", "codex"])).toEqual([]);
  });

  it("distinguishes an empty list from an absent one", () => {
    expect(scanningProviders([])).toEqual([]);
  });

  it("drops values it does not scan and keeps a stable order", () => {
    expect(scanningProviders(["opencode", "codex", "claude"])).toEqual(["claude", "codex"]);
  });
});

describe("toggleScanning", () => {
  it("turns one off without touching the other", () => {
    expect(toggleScanning(undefined, "claude")).toEqual(["codex"]);
  });

  it("turns one back on in canonical order", () => {
    expect(toggleScanning(["codex"], "claude")).toEqual(["claude", "codex"]);
  });

  it("round-trips", () => {
    const off = toggleScanning(undefined, "codex");
    expect(isScanning(off, "codex")).toBe(false);
    expect(isScanning(toggleScanning(off, "codex"), "codex")).toBe(true);
  });
});

describe("providersInScope", () => {
  it("returns every scanning provider for the overview", () => {
    expect(providersInScope("overview", undefined)).toEqual(["claude", "codex"]);
  });

  it("narrows to the selected provider", () => {
    expect(providersInScope("claude", undefined)).toEqual(["claude"]);
  });

  it("never resurrects a provider whose scanning is off", () => {
    // 스코프로 고른 것과 스캔 대상은 별개다 — 꺼둔 걸 고르면 비어야 한다.
    expect(providersInScope("codex", ["claude"])).toEqual([]);
  });
});

describe("providerSummaryCounts", () => {
  it("counts enabled and with-data separately", () => {
    expect(providerSummaryCounts(undefined, { claude: 1200, codex: 0 })).toEqual({
      enabled: 2,
      withData: 1,
    });
  });

  it("ignores totals from a provider that is switched off", () => {
    expect(providerSummaryCounts(["claude"], { claude: 5, codex: 999 })).toEqual({
      enabled: 1,
      withData: 1,
    });
  });
});

describe("isUsageScope", () => {
  it("accepts the overview and scannable providers only", () => {
    expect(isUsageScope("overview")).toBe(true);
    expect(isUsageScope("claude")).toBe(true);
    expect(isUsageScope("opencode")).toBe(false);
  });
});
